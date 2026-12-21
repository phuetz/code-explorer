//! The `serve` command: starts an HTTP server for the web UI and MCP HTTP endpoint.
//!
//! `/api/chat` — Server-Sent Events (SSE) chat endpoint.
//!
//! Request body (JSON):
//! ```json
//! {
//!   "question": "Explain the CasesController",
//!   "repo": "sample-app",
//!   "history": [
//!     { "role": "user",      "content": "Previous question" },
//!     { "role": "assistant", "content": "Previous answer"   }
//!   ]
//! }
//! ```
//!
//! Response: SSE stream of text deltas, terminated by `data: [DONE]`.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;

use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path as AxumPath, Query},
    extract::{Request, State},
    http::{header, HeaderName, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::sse::{Event, KeepAlive},
    response::Response,
    response::Sse,
    response::{IntoResponse, Redirect},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;
use tower_http::cors::{AllowOrigin, CorsLayer};
#[cfg(not(unix))]
use tower_http::services::ServeDir;

use code_explorer_core::storage::repo_manager::{registry_entry_id, RegistryEntry};
use code_explorer_mcp::backend::local::LocalBackend;
use code_explorer_mcp::transport::http::{mcp_http_router_with_auth, SharedBackend};

const MAX_CHAT_QUESTION_CHARS: usize = 16_000;
const MAX_CHAT_HISTORY_MESSAGES: usize = 12;
const MAX_CHAT_HISTORY_CONTENT_CHARS: usize = 16_000;
const MAX_CHAT_HISTORY_TOTAL_CHARS: usize = 48_000;
const MAX_WORKDOC_BYTES: usize = 25 * 1024 * 1024;
const MAX_WORKDOC_EXPORT_MARKDOWN_BYTES: usize = 8 * 1024 * 1024;
const MAX_WORKDOC_STATE_BYTES: usize = 16 * 1024 * 1024;
const MAX_WORKDOC_QUESTIONS: usize = 120;
const WORKDOC_CONTEXT_CHARS: usize = 1_400;
const MAX_WORKDOC_STATE_LIST: i64 = 50;

#[derive(Deserialize)]
struct ChatRequest {
    question: String,
    #[serde(default)]
    repo: String,
    /// Optional conversation history for multi-turn context.
    /// Each entry: { "role": "user"|"assistant", "content": "..." }
    #[serde(default)]
    history: Vec<HistoryEntry>,
}

#[derive(Deserialize, Clone)]
struct HistoryEntry {
    role: String,
    content: String,
}

#[derive(Deserialize)]
struct WorkdocExtractQuery {
    #[serde(default, alias = "fileName")]
    file_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocExportRequest {
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    title: Option<String>,
    markdown: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocStateRequest {
    document: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocStateResponse {
    id: String,
    saved_at_unix_ms: u64,
    document: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocStateSummary {
    id: String,
    filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo_name: Option<String>,
    imported_at: u64,
    saved_at_unix_ms: u64,
    question_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocStateListResponse {
    documents: Vec<WorkdocStateSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocDeleteResponse {
    id: String,
    deleted: bool,
}

#[derive(Debug)]
struct WorkdocStateMetadata {
    id: String,
    filename: String,
    repo: Option<String>,
    repo_name: Option<String>,
    imported_at: u64,
    question_count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocExtractResponse {
    document: WorkdocDocumentSummary,
    questions: Vec<WorkdocQuestion>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    question_groups: Vec<WorkdocQuestionGroup>,
    source_markdown: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocDocumentSummary {
    filename: String,
    bytes: usize,
    markdown_chars: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkdocQuestion {
    pub(crate) id: String,
    pub(crate) order: usize,
    pub(crate) label: String,
    pub(crate) text: String,
    pub(crate) context: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocQuestionGroup {
    id: String,
    label: String,
    color: WorkdocQuestionGroupColor,
    question_count: usize,
    question_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkdocQuestionGroupColor {
    family: String,
    label: String,
    value: String,
}

fn http_auth_token() -> Option<Arc<String>> {
    std::env::var("CODE_EXPLORER_HTTP_TOKEN")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(Arc::new)
}

fn is_loopback_host(host: &str) -> bool {
    let normalized = host.trim().trim_start_matches('[').trim_end_matches(']');
    normalized.eq_ignore_ascii_case("localhost")
        || normalized
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

fn is_loopback_origin(origin: &str) -> bool {
    let Ok(uri) = origin.parse::<Uri>() else {
        return false;
    };

    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return false;
    }
    if uri
        .path_and_query()
        .map(|path_and_query| path_and_query.as_str() != "/")
        .unwrap_or(false)
    {
        return false;
    }

    let Some(authority) = uri.authority() else {
        return false;
    };
    if authority.as_str().contains('@') {
        return false;
    }

    uri.host().map(is_loopback_host).unwrap_or(false)
}

fn validate_chat_payload(payload: &ChatRequest) -> Result<(), (StatusCode, String)> {
    let question_chars = payload.question.chars().count();
    if payload.question.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Question is required.".to_string()));
    }
    if question_chars > MAX_CHAT_QUESTION_CHARS {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Question is too large ({} chars, max {}).",
                question_chars, MAX_CHAT_QUESTION_CHARS
            ),
        ));
    }
    if payload.history.len() > MAX_CHAT_HISTORY_MESSAGES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Chat history is too large ({} messages, max {}).",
                payload.history.len(),
                MAX_CHAT_HISTORY_MESSAGES
            ),
        ));
    }

    let mut total_history_chars = 0usize;
    for entry in &payload.history {
        if entry.role != "user" && entry.role != "assistant" {
            return Err((
                StatusCode::BAD_REQUEST,
                "History role must be either 'user' or 'assistant'.".to_string(),
            ));
        }
        let entry_chars = entry.content.chars().count();
        if entry_chars > MAX_CHAT_HISTORY_CONTENT_CHARS {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                format!(
                    "A chat history message is too large ({} chars, max {}).",
                    entry_chars, MAX_CHAT_HISTORY_CONTENT_CHARS
                ),
            ));
        }
        total_history_chars = total_history_chars.saturating_add(entry_chars);
    }

    if total_history_chars > MAX_CHAT_HISTORY_TOTAL_CHARS {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Chat history is too large ({} chars, max {}).",
                total_history_chars, MAX_CHAT_HISTORY_TOTAL_CHARS
            ),
        ));
    }

    Ok(())
}

async fn auth_middleware(
    State(token): State<Arc<String>>,
    request: Request,
    next: Next,
) -> Response {
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|value| code_explorer_core::secret_store::constant_time_eq(value, token.as_str()))
        .unwrap_or(false)
        || request
            .headers()
            .get("x-api-key")
            .and_then(|value| value.to_str().ok())
            .map(|value| code_explorer_core::secret_store::constant_time_eq(value, token.as_str()))
            .unwrap_or(false);

    if !authorized {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Missing or invalid HTTP auth token" })),
        )
            .into_response();
    }

    next.run(request).await
}

/// How `serve` authenticates callers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AuthPolicy {
    /// Every protected route requires this token.
    Token(Arc<String>),
    /// No authentication (explicit opt-in, loopback only).
    Disabled,
}

/// Decide how `serve` authenticates, before binding anything.
///
/// Binding to `127.0.0.1` does not isolate the server from other accounts of
/// the same machine, and the API reads any file of an indexed repository
/// (`.env` included) and drives the stored LLM key. A token is therefore
/// required by default; running without one is an explicit, loopback-only
/// opt-in (`--insecure-no-auth`).
fn resolve_auth_policy(
    host: &str,
    token: Option<Arc<String>>,
    insecure_no_auth: bool,
) -> Result<AuthPolicy, String> {
    if insecure_no_auth && !is_loopback_host(host) {
        return Err("--no-auth / --insecure-no-auth is only accepted on a loopback host".into());
    }
    if let Some(token) = token {
        return Ok(AuthPolicy::Token(token));
    }
    if insecure_no_auth {
        return Ok(AuthPolicy::Disabled);
    }
    Ok(AuthPolicy::Token(Arc::new(
        code_explorer_core::secret_store::generate_http_token(),
    )))
}

/// Decode `%XX` escapes of a URL path. `None` when the result is not UTF-8 or
/// carries a NUL.
fn percent_decode_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    (!decoded.contains('\0')).then_some(decoded)
}

/// Whether the file a request path maps to stays inside `root` once symlinks
/// are resolved. A path that does not exist is left to the file service (404).
#[cfg(not(unix))]
fn static_request_stays_inside(root: &Path, request_path: &str, allow_hard_links: bool) -> bool {
    let Some(decoded) = percent_decode_path(request_path) else {
        return false;
    };
    if decoded.contains('\\') {
        return false;
    }
    let mut candidate = root.to_path_buf();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => return false,
            part => candidate.push(part),
        }
    }
    let Ok(resolved) = candidate.canonicalize() else {
        return true;
    };
    if !resolved.starts_with(root) || !is_servable_file_or_dir(&resolved, allow_hard_links) {
        return false;
    }
    // A directory is answered with its `index.html`, which may itself be a link.
    if resolved.is_dir() {
        if let Ok(index) = resolved.join("index.html").canonicalize() {
            return index.starts_with(root) && is_servable_file_or_dir(&index, allow_hard_links);
        }
    }
    true
}

/// A hard link has no target to resolve: `canonicalize` cannot tell a second
/// name for a file elsewhere on the disk from a regular file. Files with more
/// than one name are therefore not served, unless the operator opts in with
/// `CODE_EXPLORER_ALLOW_HARDLINKED_STATIC=1` (trees built with `cp -l`,
/// `rsync --link-dest`, pnpm-style stores...).
#[cfg(not(unix))]
fn is_servable_file_or_dir(path: &Path, allow_hard_links: bool) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !allow_hard_links {
            if let Ok(meta) = std::fs::metadata(path) {
                if meta.is_file() && meta.nlink() > 1 {
                    return false;
                }
            }
        }
    }
    let _ = (path, allow_hard_links);
    true
}

fn allow_hardlinked_static() -> bool {
    std::env::var("CODE_EXPLORER_ALLOW_HARDLINKED_STATIC").is_ok_and(|v| v == "1")
}

/// The public shell and generated documentation retain their root descriptor.
/// Path resolution may help preserve an internal symlink alias, but only the
/// file opened below this descriptor is inspected and read.
#[cfg(unix)]
struct StaticRoot {
    dir: Option<std::fs::File>,
    path: PathBuf,
}

#[cfg(unix)]
fn open_static_file(
    root: &StaticRoot,
    request_path: &str,
    allow_hard_links: bool,
) -> std::io::Result<std::fs::File> {
    use code_explorer_core::confined_fs::open_beneath;
    use std::os::unix::fs::MetadataExt;
    let invalid = || std::io::Error::new(std::io::ErrorKind::NotFound, "static file unavailable");
    let dir = root.dir.as_ref().ok_or_else(invalid)?;
    let decoded = percent_decode_path(request_path).ok_or_else(invalid)?;
    if decoded.contains('\\') {
        return Err(invalid());
    }
    let mut relative = PathBuf::new();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(invalid()),
            name => relative.push(name),
        }
    }
    let mut file = open_beneath(dir, &relative).or_else(|_| {
        // Preserve aliases into this tree. The canonical name is translated
        // to a relative path, then opened again with nofollow *below the FD*.
        // Never hand the original or canonical pathname to a file service.
        let resolved = root.path.join(&relative).canonicalize()?;
        let inside = resolved.strip_prefix(&root.path).map_err(|_| invalid())?;
        open_beneath(dir, inside)
    })?;
    if file.metadata()?.is_dir() {
        file = open_beneath(&file, Path::new("index.html"))?;
    }
    let metadata = file.metadata()?;
    if !metadata.is_file() || (!allow_hard_links && metadata.nlink() > 1) {
        return Err(invalid());
    }
    Ok(file)
}

#[cfg(unix)]
async fn static_from_descriptor(State(root): State<Arc<StaticRoot>>, request: Request) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Ok(file) = open_static_file(&root, request.uri().path(), allow_hardlinked_static()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(metadata) = file.metadata() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let decoded = percent_decode_path(request.uri().path()).unwrap_or_default();
    let mime = match Path::new(&decoded).extension().and_then(|e| e.to_str()) {
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("txt" | "md" | "csv") => "text/plain; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("wasm") => "application/wasm",
        Some("pdf") => "application/pdf",
        Some("html") | None => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    };
    let size = metadata.len();
    let mut selection = None;
    if request.method() == Method::GET {
        if let Some(range) = request
            .headers()
            .get(header::RANGE)
            .and_then(|h| h.to_str().ok())
            .and_then(|r| r.strip_prefix("bytes="))
        {
            // Multiple ranges may be ignored per HTTP semantics: return the full
            // representation. Single ranges cover browser PDF/media readers.
            if !range.contains(',') {
                let bounds = range.split_once('-').and_then(|(start, end)| {
                    if start.is_empty() {
                        let count = end.parse::<u64>().ok()?.min(size);
                        (count > 0).then(|| (size - count, size - 1))
                    } else {
                        let start = start.parse::<u64>().ok()?;
                        let end = if end.is_empty() {
                            size.checked_sub(1)?
                        } else {
                            end.parse::<u64>().ok()?.min(size.checked_sub(1)?)
                        };
                        (start < size && start <= end).then_some((start, end))
                    }
                });
                let Some(bounds) = bounds else {
                    return Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                        .body(Body::empty())
                        .unwrap();
                };
                selection = Some(bounds);
            }
        }
    }
    let (offset, length) = selection
        .map(|(start, end)| (start, end - start + 1))
        .unwrap_or((0, size));
    let body = if request.method() == Method::HEAD {
        Body::empty()
    } else {
        let mut file = tokio::fs::File::from_std(file);
        if file.seek(std::io::SeekFrom::Start(offset)).await.is_err() {
            return StatusCode::NOT_FOUND.into_response();
        }
        let stream = futures_util::stream::try_unfold(file.take(length), |mut file| async move {
            let mut buffer = vec![0; 64 * 1024];
            let count = file.read(&mut buffer).await?;
            if count == 0 {
                Ok::<_, std::io::Error>(None)
            } else {
                buffer.truncate(count);
                Ok(Some((Bytes::from(buffer), file)))
            }
        });
        Body::from_stream(stream)
    };
    let mut response = Response::builder()
        .status(if selection.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, length)
        .header(header::ACCEPT_RANGES, "bytes")
        .header("x-content-type-options", "nosniff");
    if let Some((start, end)) = selection {
        response = response.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    response.body(body).unwrap()
}

#[cfg(not(unix))]
async fn contain_static_middleware(
    State(root): State<Arc<PathBuf>>,
    request: Request,
    next: Next,
) -> Response {
    if static_request_stays_inside(&root, request.uri().path(), allow_hardlinked_static()) {
        next.run(request).await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

/// Generated docs require the API token; the bundled web shell is public.
fn static_fallback(dir: PathBuf, token: Option<Arc<String>>) -> Router {
    #[cfg(unix)]
    let router = {
        let opened = code_explorer_core::confined_fs::open_directory(&dir).ok();
        let root = Arc::new(StaticRoot {
            dir: opened,
            path: dir.canonicalize().unwrap_or(dir),
        });
        Router::new()
            .fallback(static_from_descriptor)
            .with_state(root)
    };
    #[cfg(not(unix))]
    let router =
        {
            let root = Arc::new(dir.canonicalize().unwrap_or_else(|_| dir.clone()));
            Router::new().fallback_service(ServeDir::new(dir)).layer(
                middleware::from_fn_with_state(root, contain_static_middleware),
            )
        };
    match token {
        Some(token) => router.layer(middleware::from_fn_with_state(token, auth_middleware)),
        None => router,
    }
}

pub async fn run(
    port: u16,
    host: &str,
    insecure_no_auth: bool,
    sfd_tools: bool,
    all_tools: bool,
    storage: code_explorer_core::storage::repo_manager::IndexStorage,
) -> anyhow::Result<()> {
    storage.check_registry()?;
    let configured_token = http_auth_token();
    let generated_token = configured_token.is_none() && !insecure_no_auth;
    let auth_token = match resolve_auth_policy(host, configured_token, insecure_no_auth)
        .map_err(anyhow::Error::msg)?
    {
        AuthPolicy::Token(token) => Some(token),
        AuthPolicy::Disabled => {
            eprintln!(
                "WARNING: --insecure-no-auth: the HTTP API on {host} is NOT authenticated. Every local account can read the indexed repositories and use the stored LLM key."
            );
            None
        }
    };

    if generated_token {
        if let Some(token) = &auth_token {
            eprintln!("Session HTTP token (Authorization: Bearer): {token}");
        }
    }

    let mut backend = LocalBackend::with_index_storage(storage)
        .with_sfd_tools(sfd_tools)
        .with_all_tools(all_tools);
    if let Err(e) = backend.init() {
        eprintln!("Warning: failed to initialize backend: {e}");
    }

    let shared: SharedBackend = Arc::new(Mutex::new(backend));

    // CORS -- allow browser access from bundled UI and loopback dev servers,
    // including custom ChatPort values chosen by the launcher.
    let cors = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::AUTHORIZATION,
            HeaderName::from_static("x-api-key"),
        ])
        .allow_origin(AllowOrigin::predicate(|origin, _request_parts| {
            origin.to_str().map(is_loopback_origin).unwrap_or(false)
        }));

    let chat_routes = Router::new()
        .route("/api/chat", post(chat_handler).get(chat_get_redirect))
        .route(
            "/api/workdocs/extract",
            post(workdoc_extract_handler).layer(DefaultBodyLimit::max(MAX_WORKDOC_BYTES)),
        )
        .route(
            "/api/workdocs/export/docx",
            post(workdoc_export_docx_handler).layer(DefaultBodyLimit::max(
                MAX_WORKDOC_EXPORT_MARKDOWN_BYTES + 4096,
            )),
        )
        .route(
            "/api/workdocs/state",
            get(workdoc_list_state_handler)
                .post(workdoc_save_state_handler)
                .put(workdoc_save_state_handler)
                .layer(DefaultBodyLimit::max(MAX_WORKDOC_STATE_BYTES + 4096)),
        )
        .route(
            "/api/workdocs/state/:id",
            get(workdoc_get_state_handler).delete(workdoc_delete_state_handler),
        );
    let chat_routes = if let Some(token) = auth_token.clone() {
        chat_routes.route_layer(middleware::from_fn_with_state(token, auth_middleware))
    } else {
        chat_routes
    };

    // Base router from MCP, plus the chat endpoint using the same optional
    // bearer token gate (`CODE_EXPLORER_HTTP_TOKEN`) as the MCP HTTP routes.
    let app = mcp_http_router_with_auth(auth_token.clone())
        .merge(chat_routes)
        .layer(cors);

    // Static file serving — two candidates, first match wins.
    //
    // 1. `<binary_dir>/web/` — used by the portable USB kit. The packaging
    //    script copies `chat-ui/dist/` here so visiting the server root
    //    in a browser loads the React UI directly, no `npm run dev` required.
    // 2. `<cwd>/.codeexplorer/docs/` — legacy: the generated documentation HTML
    //    of whatever repo `code-explorer serve` was started in.
    let bin_web_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("web")))
        .filter(|d| d.exists());
    let cwd_docs_dir = std::env::current_dir()?.join(".codeexplorer").join("docs");

    let app = if let Some(web_dir) = bin_web_dir {
        println!("Serving chat-ui from {}", web_dir.display());
        app.fallback_service(static_fallback(web_dir, None))
    } else if cwd_docs_dir.exists() {
        println!("Serving documentation from {}", cwd_docs_dir.display());
        app.fallback_service(static_fallback(cwd_docs_dir, auth_token))
    } else {
        app
    };

    let app = app.with_state(shared);

    let addr = format!("{host}:{port}");
    println!("Code Explorer HTTP server starting on http://{addr}");
    println!("  Documentation: http://{addr}/index.html");
    println!("  Chat API:      POST http://{addr}/api/chat  (SSE)");
    println!("  MCP endpoint:  POST http://{addr}/mcp");
    println!("  Press Ctrl+C to stop");

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    println!("Server stopped.");
    Ok(())
}

async fn chat_handler(
    State(backend): State<SharedBackend>,
    Json(payload): Json<ChatRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    validate_chat_payload(&payload)?;

    let backend_guard = backend.lock().await;

    // Resolve repo path from the selected project. The React UI may send a
    // public registry id, while older callers send the display name.
    let registry = backend_guard.registry();
    let repo_entry = resolve_chat_repo_entry(&backend_guard, &payload.repo, registry)?;
    let repo_path = std::path::PathBuf::from(repo_entry.path.clone());
    let repo_tool_label = registry_entry_id(&repo_entry);
    drop(backend_guard);

    let question = payload.question;
    let history = payload.history;

    // Build prior turn messages for context window (last 6 turns = 12 messages)
    let history_context: String = history
        .iter()
        .rev()
        .take(6)
        .rev()
        .map(|h| format!("**{}**: {}", h.role, h.content))
        .collect::<Vec<_>>()
        .join("\n\n");
    let augmented_question = if history_context.is_empty() {
        question
    } else {
        format!(
            "{}\n\n---\n*Contexte de la conversation précédente :*\n{}",
            question, history_context
        )
    };

    // Channel feeds the SSE stream. The tool-loop runs in a tokio::spawn
    // (no spawn_blocking — ask_question_with_tools is fully async) and the
    // callback bridges StreamEvent → typed SSE Event.
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let tx_cb = tx.clone();
    let backend_for_loop = backend.clone();

    tokio::spawn(async move {
        let stream_cb = Box::new(move |ev: super::ask::StreamEvent| {
            let event = match ev {
                super::ask::StreamEvent::Delta(text) => Event::default().data(text),
                super::ask::StreamEvent::ToolCallStart { id, name, args } => {
                    Event::default().event("tool_call").data(
                        serde_json::json!({
                            "phase": "start",
                            "id": id,
                            "name": name,
                            "args": args,
                        })
                        .to_string(),
                    )
                }
                super::ask::StreamEvent::ToolCallEnd { id, name, success } => {
                    Event::default().event("tool_call").data(
                        serde_json::json!({
                            "phase": "end",
                            "id": id,
                            "name": name,
                            "success": success,
                        })
                        .to_string(),
                    )
                }
            };
            let _ = tx_cb.send(Ok::<Event, Infallible>(event));
        });

        let result = super::ask::ask_question_with_tools(
            &augmented_question,
            &repo_path,
            backend_for_loop,
            Some(&repo_tool_label),
            Some(stream_cb),
        )
        .await;

        match result {
            Ok(_) => {
                let _ = tx.send(Ok(Event::default().data("[DONE]")));
            }
            Err(e) => {
                let _ = tx.send(Ok(Event::default()
                    .event("error")
                    .data(format!("Error: {}", e))));
                let _ = tx.send(Ok(Event::default().data("[DONE]")));
            }
        }
    });

    let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(rx);
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn workdoc_extract_handler(
    Query(query): Query<WorkdocExtractQuery>,
    body: Bytes,
) -> Result<Json<WorkdocExtractResponse>, (StatusCode, String)> {
    if body.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Le document de travail est vide.".to_string(),
        ));
    }
    if body.len() > MAX_WORKDOC_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Le document est trop volumineux ({} octets, max {}).",
                body.len(),
                MAX_WORKDOC_BYTES
            ),
        ));
    }

    let filename = sanitize_workdoc_filename(query.file_name.as_deref().unwrap_or("document.docx"));
    if !filename.to_ascii_lowercase().ends_with(".docx") {
        return Err((
            StatusCode::BAD_REQUEST,
            "Seuls les documents .docx sont supportés pour l'instant.".to_string(),
        ));
    }

    let document_bytes = body.len();
    let (markdown, colored_paragraphs) = tokio::task::spawn_blocking(move || {
        let temp = WorkdocTempFile::new(&body)
            .map_err(|err| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
        let markdown =
            code_explorer_rag::docx::docx_to_markdown_with_images(&temp.path).map_err(|err| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("Impossible de lire le document DOCX: {err}"),
                )
            })?;
        let colors =
            code_explorer_rag::docx::docx_colored_paragraphs(&temp.path).unwrap_or_default();
        Ok((markdown, colors))
    })
    .await
    .map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Tâche de lecture DOCX interrompue: {err}"),
        )
    })??;

    let questions = extract_workdoc_questions(&markdown);
    let question_groups = collect_workdoc_question_groups(&questions, &colored_paragraphs);
    Ok(Json(WorkdocExtractResponse {
        document: WorkdocDocumentSummary {
            filename,
            bytes: document_bytes,
            markdown_chars: markdown.chars().count(),
        },
        questions,
        question_groups,
        source_markdown: markdown,
    }))
}

async fn workdoc_export_docx_handler(
    Json(payload): Json<WorkdocExportRequest>,
) -> Result<Response, (StatusCode, String)> {
    validate_workdoc_export_payload(&payload)?;

    let filename = sanitize_workdoc_export_filename(payload.filename.as_deref(), "docx");
    let title = payload
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Réponses Code Explorer");
    let markdown = payload.markdown;
    let title = title.to_string();
    let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let temp = WorkdocTempFile::new(&[])?;
        super::export_docx::export_markdown_as_docx(&markdown, &temp.path, &title)?;
        Ok(std::fs::read(&temp.path)?)
    })
    .await
    .map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Tâche d'export DOCX interrompue: {err}"),
        )
    })?
    .map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Impossible de générer le DOCX: {err}"),
        )
    })?;

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        )
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .body(Body::from(bytes))
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Impossible de préparer la réponse DOCX: {err}"),
            )
        })
}

async fn workdoc_save_state_handler(
    Json(payload): Json<WorkdocStateRequest>,
) -> Result<Json<WorkdocStateResponse>, (StatusCode, String)> {
    let db_path = workdoc_state_db_path();
    let document = payload.document;
    let saved = tokio::task::spawn_blocking(move || upsert_workdoc_state_at(&db_path, &document))
        .await
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Sauvegarde du document interrompue: {err}"),
            )
        })?
        .map_err(workdoc_state_error_status)?;
    Ok(Json(saved))
}

async fn workdoc_get_state_handler(
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WorkdocStateResponse>, (StatusCode, String)> {
    let db_path = workdoc_state_db_path();
    let document_id = id.clone();
    let loaded = tokio::task::spawn_blocking(move || load_workdoc_state_at(&db_path, &document_id))
        .await
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Lecture du document interrompue: {err}"),
            )
        })?
        .map_err(workdoc_state_error_status)?;

    loaded.map(Json).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("Document de travail introuvable: {id}"),
        )
    })
}

async fn workdoc_list_state_handler() -> Result<Json<WorkdocStateListResponse>, (StatusCode, String)>
{
    let db_path = workdoc_state_db_path();
    let documents = tokio::task::spawn_blocking(move || list_workdoc_states_at(&db_path))
        .await
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Liste des documents interrompue: {err}"),
            )
        })?
        .map_err(workdoc_state_error_status)?;

    Ok(Json(WorkdocStateListResponse { documents }))
}

async fn workdoc_delete_state_handler(
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WorkdocDeleteResponse>, (StatusCode, String)> {
    let db_path = workdoc_state_db_path();
    let document_id = id.clone();
    let deleted =
        tokio::task::spawn_blocking(move || delete_workdoc_state_at(&db_path, &document_id))
            .await
            .map_err(|err| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Suppression du document interrompue: {err}"),
                )
            })?
            .map_err(workdoc_state_error_status)?;

    Ok(Json(WorkdocDeleteResponse { id, deleted }))
}

fn workdoc_state_error_status(message: String) -> (StatusCode, String) {
    if message.contains("invalide")
        || message.contains("requis")
        || message.contains("trop volumineux")
        || message.contains("trop de questions")
    {
        (StatusCode::BAD_REQUEST, message)
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

fn validate_workdoc_export_payload(
    payload: &WorkdocExportRequest,
) -> Result<(), (StatusCode, String)> {
    if payload.markdown.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Le livrable Markdown à exporter est vide.".to_string(),
        ));
    }
    let markdown_bytes = payload.markdown.len();
    if markdown_bytes > MAX_WORKDOC_EXPORT_MARKDOWN_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Le livrable est trop volumineux pour l'export DOCX ({} octets, max {}).",
                markdown_bytes, MAX_WORKDOC_EXPORT_MARKDOWN_BYTES
            ),
        ));
    }
    Ok(())
}

fn workdoc_state_db_path() -> PathBuf {
    if let Some(path) = std::env::var_os("CODE_EXPLORER_WORKDOC_DB")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
    {
        return path;
    }

    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(std::env::temp_dir)
        .join(".codeexplorer")
        .join("workdocs.sqlite3")
}

fn upsert_workdoc_state_at(
    db_path: &Path,
    document: &Value,
) -> Result<WorkdocStateResponse, String> {
    let metadata = validate_workdoc_state_document(document)?;
    let document_json = serde_json::to_string(document)
        .map_err(|err| format!("Document de travail invalide: {err}"))?;
    if document_json.len() > MAX_WORKDOC_STATE_BYTES {
        return Err(format!(
            "Document de travail trop volumineux ({} octets, max {}).",
            document_json.len(),
            MAX_WORKDOC_STATE_BYTES
        ));
    }

    let saved_at_unix_ms = unix_time_ms();
    let conn = open_workdoc_state_db_at(db_path)?;
    let response_id = metadata.id.clone();
    conn.execute(
        r#"
        INSERT INTO work_documents (
            id,
            filename,
            repo,
            repo_name,
            imported_at,
            updated_at,
            question_count,
            document_json
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(id) DO UPDATE SET
            filename = excluded.filename,
            repo = excluded.repo,
            repo_name = excluded.repo_name,
            imported_at = excluded.imported_at,
            updated_at = excluded.updated_at,
            question_count = excluded.question_count,
            document_json = excluded.document_json
        "#,
        params![
            metadata.id,
            metadata.filename,
            metadata.repo,
            metadata.repo_name,
            metadata.imported_at as i64,
            saved_at_unix_ms as i64,
            metadata.question_count as i64,
            document_json,
        ],
    )
    .map_err(|err| format!("Impossible de sauvegarder le document SQLite: {err}"))?;

    Ok(WorkdocStateResponse {
        id: response_id,
        saved_at_unix_ms,
        document: document.clone(),
    })
}

fn load_workdoc_state_at(db_path: &Path, id: &str) -> Result<Option<WorkdocStateResponse>, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("Identifiant de document requis.".to_string());
    }
    let conn = open_workdoc_state_db_at(db_path)?;
    let row = conn
        .query_row(
            "SELECT updated_at, document_json FROM work_documents WHERE id = ?1",
            params![id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|err| format!("Impossible de charger le document SQLite: {err}"))?;

    row.map(|(saved_at, document_json)| {
        serde_json::from_str::<Value>(&document_json)
            .map_err(|err| format!("Document SQLite invalide: {err}"))
            .map(|document| WorkdocStateResponse {
                id: id.to_string(),
                saved_at_unix_ms: saved_at.max(0) as u64,
                document,
            })
    })
    .transpose()
}

fn list_workdoc_states_at(db_path: &Path) -> Result<Vec<WorkdocStateSummary>, String> {
    let conn = open_workdoc_state_db_at(db_path)?;
    let mut stmt = conn
        .prepare(
            r#"
            SELECT id, filename, repo, repo_name, imported_at, updated_at, question_count
            FROM work_documents
            ORDER BY updated_at DESC
            LIMIT ?1
            "#,
        )
        .map_err(|err| format!("Impossible de préparer la liste SQLite: {err}"))?;

    let rows = stmt
        .query_map(params![MAX_WORKDOC_STATE_LIST], |row| {
            Ok(WorkdocStateSummary {
                id: row.get(0)?,
                filename: row.get(1)?,
                repo: row.get(2)?,
                repo_name: row.get(3)?,
                imported_at: row.get::<_, i64>(4)?.max(0) as u64,
                saved_at_unix_ms: row.get::<_, i64>(5)?.max(0) as u64,
                question_count: row.get::<_, i64>(6)?.max(0) as usize,
            })
        })
        .map_err(|err| format!("Impossible de lire la liste SQLite: {err}"))?;

    let mut documents = Vec::new();
    for row in rows {
        documents.push(row.map_err(|err| format!("Document SQLite invalide: {err}"))?);
    }
    Ok(documents)
}

fn delete_workdoc_state_at(db_path: &Path, id: &str) -> Result<bool, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("Identifiant de document requis.".to_string());
    }
    let conn = open_workdoc_state_db_at(db_path)?;
    let changed = conn
        .execute("DELETE FROM work_documents WHERE id = ?1", params![id])
        .map_err(|err| format!("Impossible de supprimer le document SQLite: {err}"))?;
    Ok(changed > 0)
}

fn open_workdoc_state_db_at(db_path: &Path) -> Result<Connection, String> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("Impossible de créer le dossier SQLite: {err}"))?;
    }
    let conn = Connection::open(db_path)
        .map_err(|err| format!("Impossible d'ouvrir la base SQLite: {err}"))?;
    conn.busy_timeout(Duration::from_secs(3))
        .map_err(|err| format!("Impossible de configurer SQLite: {err}"))?;
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS work_documents (
            id TEXT PRIMARY KEY,
            filename TEXT NOT NULL,
            repo TEXT,
            repo_name TEXT,
            imported_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            question_count INTEGER NOT NULL,
            document_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_work_documents_updated_at
            ON work_documents(updated_at DESC);
        "#,
    )
    .map_err(|err| format!("Impossible d'initialiser la base SQLite: {err}"))?;
    Ok(conn)
}

fn validate_workdoc_state_document(document: &Value) -> Result<WorkdocStateMetadata, String> {
    if !document.is_object() {
        return Err("Document de travail invalide: objet JSON requis.".to_string());
    }
    let id = read_workdoc_json_string(document, "id")
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Document de travail invalide: id requis.".to_string())?
        .to_string();
    if id.chars().count() > 200 {
        return Err("Document de travail invalide: id trop long.".to_string());
    }

    let filename = read_workdoc_json_string(document, "filename")
        .map(str::trim)
        .filter(|filename| !filename.is_empty())
        .ok_or_else(|| "Document de travail invalide: filename requis.".to_string())?
        .to_string();
    if filename.chars().count() > 260 {
        return Err("Document de travail invalide: filename trop long.".to_string());
    }

    let question_count = document
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| "Document de travail invalide: questions requis.".to_string())?
        .len();
    if question_count > MAX_WORKDOC_QUESTIONS {
        return Err(format!(
            "Document de travail invalide: trop de questions ({} max {}).",
            question_count, MAX_WORKDOC_QUESTIONS
        ));
    }

    Ok(WorkdocStateMetadata {
        id,
        filename,
        repo: read_workdoc_json_string(document, "repo").map(str::to_string),
        repo_name: read_workdoc_json_string(document, "repoName").map(str::to_string),
        imported_at: read_workdoc_json_u64(document, "importedAt").unwrap_or_else(unix_time_ms),
        question_count,
    })
}

fn read_workdoc_json_string<'a>(document: &'a Value, key: &str) -> Option<&'a str> {
    document.get(key).and_then(Value::as_str)
}

fn read_workdoc_json_u64(document: &Value, key: &str) -> Option<u64> {
    document.get(key).and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_i64().map(|n| n.max(0) as u64))
    })
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or_default()
}

/// Keep the private directory alive until the blocking document operation finishes,
/// including when the HTTP client cancels its request.
struct WorkdocTempFile {
    _directory: code_explorer_output::local_render::WorkDir,
    path: PathBuf,
}

impl WorkdocTempFile {
    fn new(contents: &[u8]) -> anyhow::Result<Self> {
        let directory = code_explorer_output::local_render::WorkDir::new("code-explorer-workdoc")?;
        let path = directory.write(&format!("{}.docx", uuid::Uuid::new_v4()), contents)?;
        Ok(Self {
            _directory: directory,
            path,
        })
    }
}

pub(crate) fn extract_workdoc_questions(markdown: &str) -> Vec<WorkdocQuestion> {
    let lines: Vec<String> = markdown.lines().map(normalize_workdoc_line).collect();

    let candidates = collect_workdoc_question_candidates(&lines);

    let mut seen = HashSet::new();
    let mut questions = Vec::new();
    for (candidate_index, (line_index, label, text)) in candidates.iter().enumerate() {
        let dedupe_key = normalize_question_key(text);
        if dedupe_key.is_empty() || !seen.insert(dedupe_key) {
            continue;
        }

        let next_line = candidates
            .get(candidate_index + 1)
            .map(|(next_index, _, _)| *next_index)
            .unwrap_or(lines.len());
        let context = collect_workdoc_context(&lines, *line_index, next_line);
        let order = questions.len() + 1;
        let display_label = if label == "Question" {
            format!("Q{order}")
        } else {
            label.clone()
        };
        questions.push(WorkdocQuestion {
            id: format!("q-{order:03}"),
            order,
            label: display_label,
            text: text.clone(),
            context,
        });
        if questions.len() >= MAX_WORKDOC_QUESTIONS {
            break;
        }
    }

    questions
}

fn collect_workdoc_question_groups(
    questions: &[WorkdocQuestion],
    colored_paragraphs: &[code_explorer_rag::docx::DocxColoredParagraph],
) -> Vec<WorkdocQuestionGroup> {
    if questions.is_empty() || colored_paragraphs.is_empty() {
        return Vec::new();
    }

    let mut groups: Vec<WorkdocQuestionGroup> = Vec::new();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    for question in questions {
        let Some(color) = find_workdoc_question_color(question, colored_paragraphs) else {
            continue;
        };
        let group_id = format!(
            "color-{}-{}",
            color.family,
            slugify_workdoc_group_value(&color.value)
        );
        let index = *group_index.entry(group_id.clone()).or_insert_with(|| {
            let next_index = groups.len();
            groups.push(WorkdocQuestionGroup {
                id: group_id.clone(),
                label: color.label.clone(),
                color: WorkdocQuestionGroupColor {
                    family: color.family.clone(),
                    label: color.label.clone(),
                    value: color.value.clone(),
                },
                question_count: 0,
                question_ids: Vec::new(),
            });
            next_index
        });
        let group = &mut groups[index];
        group.question_count += 1;
        group.question_ids.push(question.id.clone());
    }

    groups
}

fn find_workdoc_question_color(
    question: &WorkdocQuestion,
    colored_paragraphs: &[code_explorer_rag::docx::DocxColoredParagraph],
) -> Option<code_explorer_rag::docx::DocxColorMark> {
    let question_key = normalize_question_key(&question.text);
    let question_probe = question_key
        .split_whitespace()
        .take(10)
        .collect::<Vec<_>>()
        .join(" ");
    if question_key.is_empty() || question_probe.chars().count() < 12 {
        return None;
    }

    colored_paragraphs.iter().find_map(|paragraph| {
        let color = paragraph.color.as_ref()?;
        let paragraph_key = normalize_question_key(&paragraph.text);
        if paragraph_key.is_empty() {
            return None;
        }
        let exact_or_contained =
            paragraph_key.contains(&question_key) || question_key.contains(&paragraph_key);
        let probe_match = paragraph_key.contains(&question_probe);
        (exact_or_contained || probe_match).then(|| color.clone())
    })
}

fn slugify_workdoc_group_value(value: &str) -> String {
    let slug = value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect::<String>();
    if slug.is_empty() {
        "unknown".to_string()
    } else {
        slug
    }
}

fn normalize_workdoc_line(line: &str) -> String {
    if is_workdoc_markdown_image_line(line) {
        return String::new();
    }
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_workdoc_markdown_image_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("![") && trimmed.contains("](data:image/")
}

fn collect_workdoc_question_candidates(lines: &[String]) -> Vec<(usize, String, String)> {
    let mut candidates: Vec<(usize, String, String)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some((label, text)) = parse_workdoc_question_line(line) {
            candidates.push((index, label, text));
            continue;
        }
        if let Some(label) = parse_workdoc_question_label_line(line) {
            if let Some(text) = following_workdoc_question_text(lines, index + 1) {
                candidates.push((index, label, text));
            }
        }
    }
    candidates
}

fn parse_workdoc_question_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.eq_ignore_ascii_case("question posée") {
        return None;
    }
    let line = line.trim_start_matches('#').trim();
    if is_workdoc_url_line(line) {
        return None;
    }

    let q_code = regex::Regex::new(r"^(Q\d+(?:\.\d+)*)\s*[—–-]\s*(.{6,})$").unwrap();
    if let Some(caps) = q_code.captures(line) {
        let label = caps.get(1)?.as_str().trim().to_string();
        let text = caps.get(2)?.as_str().trim().to_string();
        return Some((label, text));
    }

    let numbered = regex::Regex::new(r"^(Question\s+\d+(?:\.\d+)?)\s*[:—–-]\s*(.{12,})$").unwrap();
    if let Some(caps) = numbered.captures(line) {
        let label = caps.get(1)?.as_str().trim().to_string();
        let text = caps.get(2)?.as_str().trim().to_string();
        return Some((label, text));
    }

    let explicit = regex::Regex::new(r#"^Question\s*:\s*[«"]?\s*(.{12,})$"#).unwrap();
    if let Some(caps) = explicit.captures(line) {
        let text = caps
            .get(1)?
            .as_str()
            .trim()
            .trim_matches(['»', '"'])
            .trim()
            .to_string();
        return Some(("Question".to_string(), text));
    }

    if is_plausible_workdoc_question_text(line) && is_french_question_text(line) {
        return Some(("Question".to_string(), normalize_question_text(line)));
    }

    None
}

fn parse_workdoc_question_label_line(line: &str) -> Option<String> {
    let line = line.trim().trim_start_matches('#').trim();
    if line.is_empty() {
        return None;
    }

    let q_code = regex::Regex::new(r"^Q\d+(?:\.\d+)*$").unwrap();
    if q_code.is_match(line) {
        return Some(line.to_string());
    }

    let numbered = regex::Regex::new(r"^Question\s+\d+(?:\.\d+)?$").unwrap();
    if numbered.is_match(line) {
        return Some(line.to_string());
    }

    None
}

fn following_workdoc_question_text(lines: &[String], start: usize) -> Option<String> {
    let mut inspected = 0usize;
    for line in lines.iter().skip(start) {
        let candidate = line.trim().trim_start_matches('#').trim();
        if candidate.is_empty() {
            continue;
        }
        if parse_workdoc_question_label_line(candidate).is_some() {
            return None;
        }
        if let Some((parsed_label, parsed_text)) = parse_workdoc_question_line(candidate) {
            return (parsed_label == "Question").then_some(parsed_text);
        }
        inspected += 1;
        if is_plausible_workdoc_question_text(candidate) {
            return Some(candidate.to_string());
        }
        if inspected >= 3 {
            return None;
        }
    }
    None
}

fn is_plausible_workdoc_question_text(text: &str) -> bool {
    let chars = text.chars().count();
    (6..=800).contains(&chars)
}

fn is_french_question_text(text: &str) -> bool {
    let normalized = text
        .trim()
        .trim_matches(['"', '«', '»'])
        .to_lowercase()
        .replace('’', "'");
    if normalized.contains('?') {
        return true;
    }
    let question_starters = [
        "a quoi ",
        "à quoi ",
        "d'ou ",
        "d'où ",
        "de quoi ",
        "depuis quoi ",
        "pourquoi ",
        "comment ",
        "combien ",
        "quand ",
        "que veut ",
        "que signifie ",
        "quel ",
        "quelle ",
        "quels ",
        "quelles ",
        "est-ce ",
        "est il ",
        "est-il ",
        "idem ici",
    ];
    question_starters
        .iter()
        .any(|starter| normalized.starts_with(starter))
}

fn normalize_question_text(text: &str) -> String {
    text.trim()
        .trim_matches(['"', '«', '»'])
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_string()
}

fn is_workdoc_url_line(text: &str) -> bool {
    let trimmed = text.trim().to_ascii_lowercase();
    trimmed.starts_with("http://") || trimmed.starts_with("https://")
}

fn collect_workdoc_context(lines: &[String], start: usize, end: usize) -> String {
    let mut out = String::new();
    for line in &lines[start..end] {
        if line.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        if out.chars().count() >= WORKDOC_CONTEXT_CHARS {
            return out.chars().take(WORKDOC_CONTEXT_CHARS).collect();
        }
    }
    out
}

fn normalize_question_key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn sanitize_workdoc_filename(filename: &str) -> String {
    let mut safe = filename
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>();
    while safe.contains("--") {
        safe = safe.replace("--", "-");
    }
    safe = safe.trim_matches([' ', '-', '.']).to_string();
    if safe.is_empty() {
        "document.docx".to_string()
    } else if safe.chars().count() > 160 {
        safe.chars().take(160).collect()
    } else {
        safe
    }
}

fn sanitize_workdoc_export_filename(filename: Option<&str>, extension: &str) -> String {
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    let default_name = format!("code-explorer-document-travail.{extension}");
    let raw = filename.unwrap_or(&default_name).trim();
    let without_ext = raw
        .strip_suffix(&format!(".{extension}"))
        .or_else(|| raw.strip_suffix(&format!(".{}", extension.to_ascii_uppercase())))
        .unwrap_or(raw);
    let mut safe = without_ext
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else if c.is_whitespace() {
                '-'
            } else if c.is_alphanumeric() {
                match c {
                    'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
                    'à' | 'â' | 'ä' | 'À' | 'Â' | 'Ä' => 'a',
                    'ù' | 'û' | 'ü' | 'Ù' | 'Û' | 'Ü' => 'u',
                    'î' | 'ï' | 'Î' | 'Ï' => 'i',
                    'ô' | 'ö' | 'Ô' | 'Ö' => 'o',
                    'ç' | 'Ç' => 'c',
                    _ => '-',
                }
            } else {
                '-'
            }
        })
        .collect::<String>();
    while safe.contains("--") {
        safe = safe.replace("--", "-");
    }
    safe = safe.trim_matches([' ', '-', '.', '_']).to_string();
    if safe.is_empty() {
        default_name
    } else {
        format!(
            "{}.{}",
            safe.chars().take(120).collect::<String>(),
            extension
        )
    }
}

async fn chat_get_redirect() -> Redirect {
    Redirect::temporary("/")
}

fn resolve_chat_repo_entry(
    backend: &LocalBackend,
    requested_repo: &str,
    registry: &[RegistryEntry],
) -> Result<RegistryEntry, (StatusCode, String)> {
    let requested_repo = requested_repo.trim();
    if requested_repo.is_empty() {
        return registry.first().cloned().ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "No repository found. Run 'code-explorer analyze' first.".to_string(),
            )
        });
    }

    backend.resolve_repo(Some(requested_repo)).map_err(|_| {
        (
            StatusCode::NOT_FOUND,
            format!(
                "Repository '{requested_repo}' was not found in the Code Explorer registry. Refresh the project selector or run 'code-explorer analyze'."
            ),
        )
    })
}

async fn shutdown_signal() {
    tokio::signal::ctrl_c()
        .await
        .expect("Failed to install ctrl+c handler");
    println!("\nShutting down...");
}

#[cfg(test)]
mod tests {
    use super::{
        collect_workdoc_question_groups, delete_workdoc_state_at, extract_workdoc_questions,
        is_loopback_host, is_loopback_origin, list_workdoc_states_at, load_workdoc_state_at,
        parse_workdoc_question_line, resolve_auth_policy, sanitize_workdoc_export_filename,
        sanitize_workdoc_filename, static_fallback, upsert_workdoc_state_at,
        validate_workdoc_export_payload, workdoc_export_docx_handler, workdoc_extract_handler,
        AuthPolicy, WorkdocExportRequest, WorkdocExtractQuery, WorkdocQuestion,
    };
    use axum::{
        body::{to_bytes, Bytes},
        extract::Query,
        http::{header, StatusCode},
        Json,
    };
    use base64::Engine as _;
    use serde_json::json;
    use std::fs::File;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::{FileOptions, SimpleFileOptions};

    fn write_impacts_questionnaire_fixture() -> PathBuf {
        let dir = crate::canonical_temp_dir().join(format!(
            "code-explorer-workdoc-fixture-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Questions - Impacts.docx");
        write_test_docx(&path);
        path
    }

    fn write_test_docx(path: &Path) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options: SimpleFileOptions =
            FileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        zip.start_file("[Content_Types].xml", options).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
        )
        .unwrap();

        zip.start_file("_rels/.rels", options).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdDocument" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
        )
        .unwrap();

        zip.start_file("word/document.xml", options).unwrap();
        zip.write_all(generate_test_questionnaire_document_xml().as_bytes())
            .unwrap();

        zip.start_file("word/_rels/document.xml.rels", options)
            .unwrap();
        zip.write_all(generate_test_questionnaire_rels_xml().as_bytes())
            .unwrap();

        let tiny_png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")
            .unwrap();
        for idx in 1..=28 {
            zip.start_file(format!("word/media/image{idx}.png"), options)
                .unwrap();
            zip.write_all(&tiny_png).unwrap();
        }

        zip.finish().unwrap();
    }

    fn generate_test_questionnaire_document_xml() -> String {
        let mut body = String::new();
        body.push_str(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#);
        body.push_str(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#,
        );
        body.push_str(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Impacts</w:t></w:r></w:p>"#,
        );
        for idx in 1..=28 {
            body.push_str(&format!(
                r#"<w:p><w:r><w:drawing><a:blip r:embed="rId{idx}"/></w:drawing></w:r></w:p>"#
            ));
        }
        for idx in 1..=27 {
            body.push_str(&format!(
                "<w:p><w:r><w:t>Q{idx} - Quelle est la portee fonctionnelle de l'impact numero {idx} ?</w:t></w:r></w:p>"
            ));
        }
        body.push_str(r#"<w:sectPr/></w:body></w:document>"#);
        body
    }

    fn generate_test_questionnaire_rels_xml() -> String {
        let mut rels = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        );
        for idx in 1..=28 {
            rels.push_str(&format!(
                r#"<Relationship Id="rId{idx}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image{idx}.png"/>"#
            ));
        }
        rels.push_str("</Relationships>");
        rels
    }

    #[test]
    fn loopback_host_detection_accepts_local_hosts() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("[::1]"));
    }

    #[test]
    fn loopback_host_detection_rejects_network_binds() {
        assert!(!is_loopback_host("0.0.0.0"));
        assert!(!is_loopback_host("::"));
        assert!(!is_loopback_host("192.0.2.10"));
    }

    #[test]
    fn loopback_origin_detection_accepts_any_local_port() {
        assert!(is_loopback_origin("http://localhost:5175"));
        assert!(is_loopback_origin("http://127.0.0.1:5177"));
        assert!(is_loopback_origin("https://[::1]:1420"));
    }

    #[test]
    fn loopback_origin_detection_rejects_remote_and_non_http_origins() {
        assert!(!is_loopback_origin("http://192.0.2.10:5175"));
        assert!(!is_loopback_origin("https://example.com"));
        assert!(!is_loopback_origin("file://localhost/tmp"));
        assert!(!is_loopback_origin("null"));
        assert!(!is_loopback_origin("http://localhost:5175/sneaky"));
        assert!(!is_loopback_origin("http://user@localhost:5175"));
    }

    #[test]
    fn workdoc_question_parser_detects_common_shapes() {
        assert_eq!(
            parse_workdoc_question_line("Q1.1 — Paramétrage Création Groupe de Produits"),
            Some((
                "Q1.1".to_string(),
                "Paramétrage Création Groupe de Produits".to_string()
            ))
        );
        assert_eq!(
            parse_workdoc_question_line(
                "Question 12 : D'après le métier, quelles règles sont appliquées ?"
            ),
            Some((
                "Question 12".to_string(),
                "D'après le métier, quelles règles sont appliquées ?".to_string()
            ))
        );
        assert_eq!(
            parse_workdoc_question_line("Question : « À quoi correspondent ces paramétrages ? »"),
            Some((
                "Question".to_string(),
                "À quoi correspondent ces paramétrages ?".to_string()
            ))
        );
        assert_eq!(
            parse_workdoc_question_line("A quoi correspondent ces paramétrages :"),
            Some((
                "Question".to_string(),
                "A quoi correspondent ces paramétrages".to_string()
            ))
        );
        assert_eq!(
            parse_workdoc_question_line("https://example.test/records/Details?id=12345"),
            None
        );
    }

    #[test]
    fn workdoc_extraction_deduplicates_questions_and_keeps_context() {
        let markdown = r#"
# Atelier
Q1.1 — Paramétrage Création Groupe de Produits
Contexte métier important.
Question : À quoi correspondent ces paramétrages ?
Réponse déjà présente dans le document source.
Question : À quoi correspondent ces paramétrages ?
Duplicat à ignorer.
Question 2 : Comment le paiement est-il déclenché ?
Contexte technique.
"#;

        let questions = extract_workdoc_questions(markdown);

        assert_eq!(questions.len(), 3);
        assert_eq!(questions[0].id, "q-001");
        assert_eq!(questions[0].label, "Q1.1");
        assert!(questions[0].context.contains("Contexte métier important"));
        assert_eq!(questions[1].text, "À quoi correspondent ces paramétrages ?");
        assert_eq!(questions[1].label, "Q2");
        assert_eq!(questions[2].label, "Question 2");
    }

    #[test]
    fn workdoc_extraction_accepts_word_split_question_labels() {
        let markdown = r#"
# Atelier Sample
Q1.1
Paramétrage Création Groupe de Produits
Contexte métier important.

Question 2
Comment le paiement est-il déclenché ?
Contexte technique.
"#;

        let questions = extract_workdoc_questions(markdown);

        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].label, "Q1.1");
        assert_eq!(questions[0].text, "Paramétrage Création Groupe de Produits");
        assert!(questions[0].context.contains("Contexte métier important"));
        assert_eq!(questions[1].label, "Question 2");
        assert_eq!(questions[1].text, "Comment le paiement est-il déclenché ?");
    }

    #[test]
    fn workdoc_question_groups_follow_word_colors() {
        let questions = vec![
            WorkdocQuestion {
                id: "q-001".to_string(),
                order: 1,
                label: "Q1".to_string(),
                text: "Ancienne question à oublier ?".to_string(),
                context: String::new(),
            },
            WorkdocQuestion {
                id: "q-002".to_string(),
                order: 2,
                label: "Q2".to_string(),
                text: "Nouvelle question à traiter ?".to_string(),
                context: String::new(),
            },
        ];
        let paragraphs = vec![
            code_explorer_rag::docx::DocxColoredParagraph {
                text: "Ancienne question à oublier ?".to_string(),
                color: Some(code_explorer_rag::docx::DocxColorMark {
                    family: "green".to_string(),
                    label: "Vert".to_string(),
                    value: "00B050".to_string(),
                }),
            },
            code_explorer_rag::docx::DocxColoredParagraph {
                text: "Nouvelle question à traiter ?".to_string(),
                color: Some(code_explorer_rag::docx::DocxColorMark {
                    family: "blue".to_string(),
                    label: "Bleu".to_string(),
                    value: "0070C0".to_string(),
                }),
            },
        ];

        let groups = collect_workdoc_question_groups(&questions, &paragraphs);

        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].label, "Vert");
        assert_eq!(groups[0].question_ids, vec!["q-001"]);
        assert_eq!(groups[1].label, "Bleu");
        assert_eq!(groups[1].question_ids, vec!["q-002"]);
    }

    #[test]
    fn workdoc_extraction_matches_generated_impacts_questionnaire_fixture() {
        let fixture = write_impacts_questionnaire_fixture();

        let markdown = code_explorer_rag::docx::docx_to_markdown(&fixture)
            .expect("questionnaire fixture should convert to markdown");
        let questions = extract_workdoc_questions(&markdown);

        assert_eq!(questions.len(), 27);
        assert_eq!(questions[0].id, "q-001");
        assert_eq!(questions[0].label, "Q1");
        assert!(
            questions
                .iter()
                .all(|question| !question.text.starts_with("http")),
            "URL-only lines must not become work-document questions"
        );

        std::fs::remove_dir_all(fixture.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn workdoc_extract_handler_returns_react_contract_for_generated_docx() {
        let fixture = write_impacts_questionnaire_fixture();
        let bytes = std::fs::read(&fixture).expect("fixture should be readable");

        let Json(payload) = workdoc_extract_handler(
            Query(WorkdocExtractQuery {
                file_name: Some("Questions - Impacts.docx".to_string()),
            }),
            Bytes::from(bytes),
        )
        .await
        .expect("generated questionnaire fixture should be accepted");

        assert_eq!(payload.document.filename, "Questions - Impacts.docx");
        assert_eq!(payload.questions.len(), 27);
        assert!(payload.document.markdown_chars > payload.questions.len());
        assert!(payload.source_markdown.contains("Impacts"));
        assert_eq!(
            payload
                .source_markdown
                .matches("](data:image/png;base64,")
                .count(),
            28
        );
        assert!(
            payload
                .questions
                .iter()
                .all(|question| !question.context.contains("data:image/")),
            "base64 images should not leak into question prompts"
        );

        let json_payload = serde_json::to_value(&payload).expect("payload should serialize");
        assert!(json_payload.get("sourceMarkdown").is_some());
        assert!(json_payload["document"].get("markdownChars").is_some());

        std::fs::remove_dir_all(fixture.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn workdoc_temporaries_are_private_and_cleaned_on_drop() {
        use std::{fs, os::unix::fs::PermissionsExt};

        let upload = super::WorkdocTempFile::new(b"fixture").unwrap();
        let export = super::WorkdocTempFile::new(&[]).unwrap();
        let upload_path = &upload.path;
        let export_path = &export.path;
        let upload_dir = upload_path.parent().unwrap().to_owned();
        let export_dir = export_path.parent().unwrap().to_owned();
        assert_ne!(
            upload_dir, export_dir,
            "each document needs its own directory"
        );
        for path in [upload_path, export_path] {
            assert_eq!(
                fs::metadata(path.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(fs::read(upload_path).unwrap(), b"fixture");
        drop((upload, export));
        assert!(!upload_dir.exists());
        assert!(!export_dir.exists());
    }

    #[tokio::test]
    async fn workdoc_export_docx_handler_returns_downloadable_docx() {
        let payload = WorkdocExportRequest {
            filename: Some("Réponses Sample / finale.docx".to_string()),
            title: Some("Réponses Code Explorer".to_string()),
            markdown: [
                "# Réponses Code Explorer",
                "",
                "| Métadonnée | Valeur |",
                "|---|---|",
                "| Projet | sample-app |",
                "",
                "## Questions et réponses détaillées",
                "",
                "### Chapitre 1 - Q1",
                "",
                "Réponse vérifiée.",
            ]
            .join("\n"),
        };

        let response = workdoc_export_docx_handler(Json(payload))
            .await
            .expect("valid markdown should export as DOCX");

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
        assert_eq!(
            response.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"Reponses-Sample-finale.docx\""
        );
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("DOCX response body should be readable");
        assert!(
            bytes.starts_with(b"PK"),
            "DOCX response should be a zip package"
        );
        assert!(bytes.len() > 1_000);
    }

    #[test]
    fn workdoc_filename_sanitizer_keeps_docx_extension() {
        assert_eq!(
            sanitize_workdoc_filename("Questions:/Sample?.docx"),
            "Questions-Sample-.docx"
        );
        assert_eq!(sanitize_workdoc_filename(" ... "), "document.docx");
    }

    #[test]
    fn workdoc_export_payload_validation_rejects_empty_markdown() {
        let payload = WorkdocExportRequest {
            filename: None,
            title: None,
            markdown: "   ".to_string(),
        };
        assert!(validate_workdoc_export_payload(&payload)
            .unwrap_err()
            .1
            .contains("vide"));
    }

    #[test]
    fn workdoc_state_sqlite_round_trips_snapshot() {
        let db_path = crate::canonical_temp_dir().join(format!(
            "code-explorer-workdoc-state-test-{}.sqlite3",
            uuid::Uuid::new_v4()
        ));
        let document = json!({
            "id": "doc-1",
            "filename": "Questions Sample.docx",
            "importedAt": 1774500000000_u64,
            "repo": "repo_sample",
            "repoName": "sample-app",
            "sourceBytes": 1200,
            "markdownChars": 4200,
            "sourceMarkdown": "# Source",
            "questions": [
                {
                    "id": "q-1",
                    "order": 1,
                    "label": "Q1",
                    "text": "A quoi sert le workflow ?",
                    "context": "Chapitre 1",
                    "status": "answered",
                    "answer": "Réponse.\n\n## Sources\n- src/workflow.cs"
                }
            ]
        });

        let saved = upsert_workdoc_state_at(&db_path, &document)
            .expect("snapshot should be saved in SQLite");
        assert_eq!(saved.id, "doc-1");

        let loaded = load_workdoc_state_at(&db_path, "doc-1")
            .expect("snapshot should load")
            .expect("snapshot should exist");
        assert_eq!(loaded.document["filename"], "Questions Sample.docx");
        assert_eq!(loaded.document["questions"][0]["status"], "answered");

        let summaries = list_workdoc_states_at(&db_path).expect("summaries should load");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].question_count, 1);
        assert_eq!(summaries[0].repo_name.as_deref(), Some("sample-app"));

        assert!(delete_workdoc_state_at(&db_path, "doc-1").expect("delete should succeed"));
        assert!(load_workdoc_state_at(&db_path, "doc-1")
            .expect("load after delete should succeed")
            .is_none());
        let _ = std::fs::remove_file(db_path);
    }

    #[test]
    fn workdoc_export_filename_sanitizer_is_ascii_safe() {
        assert_eq!(
            sanitize_workdoc_export_filename(Some("Réponses Sample / finale.docx"), "docx"),
            "Reponses-Sample-finale.docx"
        );
        assert_eq!(
            sanitize_workdoc_export_filename(Some("../secret"), "docx"),
            "secret.docx"
        );
        assert_eq!(
            sanitize_workdoc_export_filename(Some("   "), "docx"),
            "code-explorer-document-travail.docx"
        );
    }

    // --- B2 (audit Grok 2026-10-08): authentication by default -----------------

    fn token(value: &str) -> Option<std::sync::Arc<String>> {
        Some(std::sync::Arc::new(value.to_string()))
    }

    #[test]
    fn serve_generates_authentication_by_default() {
        for host in ["127.0.0.1", "localhost", "::1", "[::1]", "0.0.0.0"] {
            let AuthPolicy::Token(token) = resolve_auth_policy(host, None, false).unwrap() else {
                panic!("missing authentication")
            };
            assert_eq!(token.len(), 64);
        }
    }

    #[test]
    fn insecure_no_auth_is_an_explicit_loopback_only_opt_in() {
        assert_eq!(
            resolve_auth_policy("127.0.0.1", None, true),
            Ok(AuthPolicy::Disabled)
        );
        for host in ["0.0.0.0", "::", "192.0.2.10", "example.com"] {
            assert!(
                resolve_auth_policy(host, None, true).is_err(),
                "--insecure-no-auth ne doit jamais ouvrir {host}"
            );
        }
    }

    #[test]
    fn configured_tokens_do_not_relax_the_loopback_only_opt_out() {
        for insecure in [false, true] {
            assert_eq!(
                resolve_auth_policy("127.0.0.1", token("t"), insecure),
                Ok(AuthPolicy::Token(token("t").unwrap()))
            );
            let external = resolve_auth_policy("0.0.0.0", token("t"), insecure);
            if insecure {
                assert!(external.is_err());
            } else {
                assert_eq!(external, Ok(AuthPolicy::Token(token("t").unwrap())));
            }
        }
    }

    /// Generated docs embed method bodies and author names: with a token set
    /// they must not be served anonymously by the static fallback.
    #[tokio::test]
    async fn generated_docs_require_the_token_when_one_is_set() {
        let dir = crate::canonical_temp_dir().join(format!(
            "code-explorer-docs-fallback-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<p>SECRET-BODY</p>").unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = static_fallback(dir.clone(), token("s3cret"));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/index.html");

        let anonymous = client.get(&url).send().await.unwrap();
        assert_eq!(anonymous.status().as_u16(), 401);
        assert!(!anonymous.text().await.unwrap().contains("SECRET-BODY"));

        let wrong = client.get(&url).bearer_auth("nope").send().await.unwrap();
        assert_eq!(wrong.status().as_u16(), 401);

        let ok = client.get(&url).bearer_auth("s3cret").send().await.unwrap();
        assert_eq!(ok.status().as_u16(), 200);
        assert!(ok.text().await.unwrap().contains("SECRET-BODY"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- Review 2026-10-08 (B2 second entry point): static directories ------

    #[cfg(unix)]
    async fn raw_get(
        addr: std::net::SocketAddr,
        path: &str,
        bearer: Option<&str>,
    ) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
        let auth = bearer
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n");
        conn.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        conn.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8_lossy(&raw).to_string();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = text
            .split_once("\r\n\r\n")
            .map(|(_, body)| body)
            .unwrap_or("")
            .to_string();
        (status, body)
    }

    #[cfg(unix)]
    async fn serve_static(dir: PathBuf, token: Option<&str>) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = static_fallback(dir, token.map(|t| std::sync::Arc::new(t.to_string())));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    }

    #[cfg(unix)]
    fn temp_tree(label: &str) -> (PathBuf, PathBuf) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let root = crate::canonical_temp_dir().join(format!(
            "code-explorer-static-{label}-{}-{nanos}",
            std::process::id()
        ));
        let web = root.join("web");
        let outside = root.join("outside");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "CANARY-OUTSIDE-FILE").unwrap();
        std::fs::write(web.join("index.html"), "<p>CANARY-WEB-INDEX</p>").unwrap();
        std::fs::write(web.join("app.js"), "console.log('ok')").unwrap();
        (web, outside)
    }

    /// A symlink inside the served directory must not hand out files that live
    /// outside it, with or without a token (the API refuses the same links).
    #[cfg(unix)]
    #[tokio::test]
    async fn static_directories_do_not_follow_links_out_of_the_served_tree() {
        let (web, outside) = temp_tree("links");
        std::os::unix::fs::symlink(outside.join("secret.txt"), web.join("leak-outside")).unwrap();
        std::os::unix::fs::symlink(&outside, web.join("dirlink")).unwrap();

        for token in [None, Some("s3cret")] {
            let addr = serve_static(web.clone(), token).await;
            let bearer = token;
            for path in [
                "/leak-outside",
                "/dirlink/secret.txt",
                "/dirlink/../outside/secret.txt",
            ] {
                let (status, body) = raw_get(addr, path, bearer).await;
                assert_eq!(status, 404, "{path} (token={token:?}): {body}");
                assert!(!body.contains("CANARY-OUTSIDE-FILE"), "{path}: fuite");
            }
        }
        let _ = std::fs::remove_dir_all(web.parent().unwrap());
    }

    /// Review 2026-10-08 (reprise 2): a hard link has no "target" to resolve, so
    /// `canonicalize` cannot tell it from a regular file. A file with several
    /// names is not served unless the operator opts in.
    #[cfg(unix)]
    #[tokio::test]
    async fn static_directories_do_not_serve_hard_links() {
        let (web, outside) = temp_tree("hard");
        std::fs::hard_link(outside.join("secret.txt"), web.join("hard.txt")).unwrap();
        let addr = serve_static(web.clone(), None).await;
        let (status, body) = raw_get(addr, "/hard.txt", None).await;
        assert_eq!(status, 404, "{body}");
        assert!(!body.contains("CANARY-OUTSIDE-FILE"));
        // The explicit opt-in (function level: the environment is process-wide).
        let root = web.canonicalize().unwrap();
        let opened = super::StaticRoot {
            dir: Some(code_explorer_core::confined_fs::open_directory(&root).unwrap()),
            path: root,
        };
        assert!(super::open_static_file(&opened, "/hard.txt", false).is_err());
        assert!(super::open_static_file(&opened, "/hard.txt", true).is_ok());
        assert!(super::open_static_file(&opened, "/app.js", false).is_ok());
        let _ = std::fs::remove_dir_all(web.parent().unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn static_directories_keep_serving_regular_files_and_inner_links() {
        let (web, _outside) = temp_tree("legit");
        std::os::unix::fs::symlink(web.join("app.js"), web.join("alias.js")).unwrap();
        let addr = serve_static(web.clone(), None).await;

        for (path, expect) in [
            ("/", "CANARY-WEB-INDEX"),
            ("/index.html", "CANARY-WEB-INDEX"),
            ("/app.js", "console.log"),
            ("/alias.js", "console.log"),
        ] {
            let (status, body) = raw_get(addr, path, None).await;
            assert_eq!(status, 200, "{path}: {body}");
            assert!(body.contains(expect), "{path}: {body}");
        }
        let _ = std::fs::remove_dir_all(web.parent().unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn static_directory_index_symlinked_outside_is_not_served() {
        let (web, outside) = temp_tree("index");
        std::fs::remove_file(web.join("index.html")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), web.join("index.html")).unwrap();
        let addr = serve_static(web.clone(), None).await;
        let (status, body) = raw_get(addr, "/", None).await;
        assert_ne!(status, 200, "{body}");
        assert!(!body.contains("CANARY-OUTSIDE-FILE"));
        let _ = std::fs::remove_dir_all(web.parent().unwrap());
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn static_server_keeps_open_root_when_name_is_swapped() {
        let (web, outside) = temp_tree("root-race");
        let app = static_fallback(web.clone(), None);
        let real = web.with_file_name("web.real");
        std::fs::rename(&web, &real).unwrap();
        std::os::unix::fs::symlink(&outside, &web).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (status, body) = raw_get(addr, "/secret.txt", None).await;
        task.abort();
        let _ = task.await;
        std::fs::remove_dir_all(web.parent().unwrap()).unwrap();
        assert_eq!(status, 404, "{body}");
        assert!(!body.contains("CANARY-OUTSIDE-FILE"), "{body}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn static_file_race_never_serves_outside_canary() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (web, outside) = temp_tree("file-race");
        let addr = serve_static(web.clone(), None).await;
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let name = web.join("race.txt");
        let secret = outside.join("secret.txt");
        let attacker = std::thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                let _ = std::os::unix::fs::symlink(&secret, &name);
                std::thread::yield_now();
                let _ = std::fs::remove_file(&name);
            }
        });
        let mut leaked = false;
        for _ in 0..1000 {
            let (_, body) = raw_get(addr, "/race.txt", None).await;
            if body.contains("CANARY-OUTSIDE-FILE") {
                leaked = true;
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        attacker.join().unwrap();
        std::fs::remove_dir_all(web.parent().unwrap()).unwrap();
        assert!(
            !leaked,
            "CANARY-OUTSIDE-FILE served anonymously during swap"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn descriptor_static_keeps_head_and_range_downloads() {
        let (web, _) = temp_tree("range");
        let addr = serve_static(web.clone(), None).await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}/app.js");
        let head = client.head(&url).send().await.unwrap();
        assert_eq!(head.status(), 200);
        assert_eq!(head.headers()["content-length"], "17");
        assert!(head.bytes().await.unwrap().is_empty());
        let response = client
            .get(&url)
            .header("Range", "bytes=0-6")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 206);
        assert_eq!(response.headers()["content-range"], "bytes 0-6/17");
        assert_eq!(response.text().await.unwrap(), "console");
        let suffix = client
            .get(&url)
            .header("Range", "bytes=-3")
            .send()
            .await
            .unwrap();
        assert_eq!(suffix.status(), 206);
        assert_eq!(suffix.text().await.unwrap(), "k')");
        let invalid = client
            .get(&url)
            .header("Range", "bytes=99-")
            .send()
            .await
            .unwrap();
        assert_eq!(invalid.status(), 416);
        std::fs::remove_dir_all(web.parent().unwrap()).unwrap();
    }
}

#[cfg(test)]
mod argon_auth_tests {
    use super::*;
    #[test]
    fn argon_serve_generates_a_unique_32_byte_session_token() {
        let AuthPolicy::Token(first) = resolve_auth_policy("127.0.0.1", None, false).unwrap()
        else {
            panic!("authentication must be enabled")
        };
        let AuthPolicy::Token(second) = resolve_auth_policy("127.0.0.1", None, false).unwrap()
        else {
            panic!("authentication must be enabled")
        };
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(first, second);
        assert!(resolve_auth_policy("0.0.0.0", token(), true).is_err());
    }
    fn token() -> Option<Arc<String>> {
        Some(Arc::new("configured-secret".into()))
    }
}
