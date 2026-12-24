//! MCP server loop: reads JSON-RPC messages, dispatches to handlers, responds.

use serde_json::{json, Value};
use tracing::{error, info};

use crate::backend::local::LocalBackend;
use crate::jsonrpc::{JsonRpcRequest, JsonRpcResponse};
use crate::transport::stdio::StdioTransport;
use crate::{prompts, resources};

/// MCP protocol version.
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Server info returned in the initialize response.
fn server_info() -> Value {
    json!({
        "name": "code-explorer",
        "version": env!("CARGO_PKG_VERSION")
    })
}

/// Start the MCP server on stdio transport.
///
/// Reads JSON-RPC messages from stdin, dispatches them, and writes
/// responses to stdout. Handles graceful shutdown on ctrl+c.
pub async fn start_mcp_server(mut backend: LocalBackend) -> crate::error::Result<()> {
    backend.use_current_repo();
    // Initialize backend (load registry)
    if let Err(e) = backend.init() {
        error!("Failed to initialize backend: {e}");
        // Continue anyway - some tools may still work
    }

    info!("Code Explorer MCP server starting on stdio");

    // Messages are read in their own task: waiting for the next one while an
    // answer is being sent must not lose a message read halfway.
    let (incoming, mut messages) = tokio::sync::mpsc::channel(1);
    tokio::spawn(async move {
        let mut transport = StdioTransport::new();
        loop {
            let message = transport.read_message().await;
            let last = !matches!(message, Ok(Some(_)));
            if incoming.send((message, transport.framing())).await.is_err() || last {
                break;
            }
        }
    });
    let mut transport = StdioTransport::new();
    // `update_index` can take minutes. It answers here when it is done, and
    // the requests received in the meantime are served without waiting for it.
    let (background, mut finished) = tokio::sync::mpsc::unbounded_channel::<JsonRpcResponse>();

    // Keep the same signal listener across requests, EOF and timer ticks.
    // Recreating it when another branch wins can discard a pending SIGINT.
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        let response = tokio::select! {
            _ = &mut interrupt => {
                info!("Received ctrl+c, shutting down MCP server");
                return Ok(());
            }
            Some(response) = finished.recv() => Some(response),
            message = messages.recv() => {
                let Some((message, framing)) = message else {
                    break;
                };
                transport.use_framing(framing);
                match message {
                    Ok(Some(raw)) => respond(&raw, &mut backend, &background).await,
                    Ok(None) => {
                        info!("Stdin closed, shutting down MCP server");
                        break;
                    }
                    Err(e) => {
                        error!("Transport error: {e}");
                        break;
                    }
                }
            }
        };
        if let Some(response) = response {
            if let Err(e) = transport.send_message(&serialize(&response)).await {
                error!("Failed to send response: {e}");
                return Ok(());
            }
        }
    }

    // The client sends nothing more, but a script that wrote its requests in one
    // go still reads: give it the answers it is waiting for. Stop as soon as
    // nobody can read them; the analysis itself goes on without this server.
    drop(background);
    let mut listening = tokio::time::interval(std::time::Duration::from_millis(250));
    loop {
        let response = tokio::select! {
            _ = &mut interrupt => break,
            _ = listening.tick() => {
                if output_is_closed() {
                    break;
                }
                continue;
            }
            response = finished.recv() => response,
        };
        let Some(response) = response else {
            break;
        };
        if transport.send_message(&serialize(&response)).await.is_err() {
            break;
        }
    }
    Ok(())
}

/// Whether the reader of the standard output is gone.
#[cfg(unix)]
fn output_is_closed() -> bool {
    // macOS reports nothing about a pipe unless at least one event is asked
    // for, not even that its reader is gone.
    let mut output = libc::pollfd {
        fd: libc::STDOUT_FILENO,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: one valid descriptor entry, and no wait.
    let ready = unsafe { libc::poll(&mut output, 1, 0) };
    ready > 0 && output.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
}

/// Not known here: the server then ends with the wait of the last request.
#[cfg(not(unix))]
fn output_is_closed() -> bool {
    false
}

fn serialize(response: &JsonRpcResponse) -> String {
    // Fallback must include "id":null to remain a valid JSON-RPC 2.0 response
    // object — strict clients drop responses that omit it.
    serde_json::to_string(response).unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"Serialization error"}}"#
            .to_string()
    })
}

/// Answer one message, or nothing for a notification and for a request whose
/// answer will come through `background`.
async fn respond(
    raw: &str,
    backend: &mut LocalBackend,
    background: &tokio::sync::mpsc::UnboundedSender<JsonRpcResponse>,
) -> Option<JsonRpcResponse> {
    match serde_json::from_str::<JsonRpcRequest>(raw) {
        Ok(request) => {
            if request.method == "tools/call"
                && request.params["name"]
                    .as_str()
                    .is_some_and(|name| backend.is_index_update(name))
            {
                let work = match backend.start_index_update(&request.params["arguments"]) {
                    Ok(work) => work,
                    Err(error) => return Some(tool_error(request.id, &error)),
                };
                let background = background.clone();
                tokio::spawn(async move {
                    let response = match work.await {
                        Ok(result) => JsonRpcResponse::success(request.id, result),
                        Err(error) => tool_error(request.id, &error),
                    };
                    let _ = background.send(response);
                });
                return None;
            }
            Some(handle_request(&request, backend).await)
        }
        Err(e) => {
            // Check if it's a notification (no id field)
            if let Ok(notif) = serde_json::from_str::<crate::jsonrpc::JsonRpcNotification>(raw) {
                info!("Received notification: {}", notif.method);
                return None;
            }
            Some(JsonRpcResponse::error(
                Value::Null,
                -32700,
                format!("Parse error: {e}"),
                None,
            ))
        }
    }
}

fn tool_error(id: Value, error: &crate::error::McpError) -> JsonRpcResponse {
    JsonRpcResponse::error(
        id,
        error.error_code(),
        error.to_string(),
        Some(error.error_data()),
    )
}

/// Handle a single JSON-RPC request and return a response.
pub async fn handle_request(
    request: &JsonRpcRequest,
    backend: &mut LocalBackend,
) -> JsonRpcResponse {
    let id = request.id.clone();

    match request.method.as_str() {
        "initialize" => JsonRpcResponse::success(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": server_info()
            }),
        ),
        "initialized" => {
            // Client acknowledgment, no response needed for notification-style
            // but since this came as a request, send empty success
            JsonRpcResponse::success(id, json!({}))
        }
        "tools/list" => JsonRpcResponse::success(id, backend.mcp_tools_list()),
        "tools/call" => {
            let tool_name = request
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !backend.mcp_tool_allowed(tool_name) {
                return tool_error(
                    id,
                    &crate::error::McpError::UnknownTool(tool_name.to_string()),
                );
            }
            let arguments = request
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match backend.call_tool(tool_name, &arguments).await {
                Ok(result) => JsonRpcResponse::success(id, result),
                Err(e) => tool_error(id, &e),
            }
        }
        "resources/list" => JsonRpcResponse::success(id, resources::resource_definitions()),
        "resources/read" => {
            let uri = request
                .params
                .get("uri")
                .and_then(|v| v.as_str())
                .unwrap_or("");

            match resources::read_resource(uri, backend.registry()) {
                Some(content) => JsonRpcResponse::success(id, content),
                None => {
                    JsonRpcResponse::error(id, -32002, format!("Resource not found: {uri}"), None)
                }
            }
        }
        "prompts/list" => JsonRpcResponse::success(id, prompts::prompt_definitions()),
        "prompts/get" => {
            let prompt_name = request
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let arguments = request
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match prompts::get_prompt(prompt_name, &arguments) {
                Some(prompt) => JsonRpcResponse::success(id, prompt),
                None => JsonRpcResponse::error(
                    id,
                    -32602,
                    format!("Unknown prompt: {prompt_name}"),
                    None,
                ),
            }
        }
        "ping" => JsonRpcResponse::success(id, json!({})),
        _ => JsonRpcResponse::method_not_found(id, &request.method),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_request(method: &str, params: Value) -> JsonRpcRequest {
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Value::Number(1.into()),
            method: method.to_string(),
            params,
        }
    }

    #[tokio::test]
    async fn test_handle_initialize() {
        let mut backend = LocalBackend::new();
        let req = make_request("initialize", json!({}));
        let resp = handle_request(&req, &mut backend).await;
        assert!(resp.result.is_some());
        let result = resp.result.unwrap();
        assert_eq!(result["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert!(result["serverInfo"]["name"]
            .as_str()
            .unwrap()
            .contains("code-explorer"));
    }

    #[tokio::test]
    async fn test_handle_tools_list() {
        let mut backend = LocalBackend::new();
        let req = make_request("tools/list", json!({}));
        let resp = handle_request(&req, &mut backend).await;
        let result = resp.result.unwrap();
        let tools = result["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);
        assert!(tools.iter().any(|tool| tool["name"] == "path"));
    }

    #[tokio::test]
    async fn first_hour_default_tools_exclude_sfd() {
        let mut backend = LocalBackend::new();
        let resp = handle_request(&make_request("tools/list", json!({})), &mut backend).await;
        let result = resp.result.unwrap();
        let tools = result["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);
        assert!(!tools.iter().any(|t| t["name"] == "write_sfd_draft"));
        let call = handle_request(
            &make_request(
                "tools/call",
                json!({"name": "write_sfd_draft", "arguments": {}}),
            ),
            &mut backend,
        )
        .await;
        assert_eq!(call.error.unwrap().message, "Unknown tool: write_sfd_draft");
    }

    #[tokio::test]
    async fn first_hour_sfd_option_adds_exactly_three_tools() {
        let mut backend = LocalBackend::new().with_sfd_tools(true);
        let resp = handle_request(&make_request("tools/list", json!({})), &mut backend).await;
        let result = resp.result.unwrap();
        let tools = result["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 11);
        for name in ["list_sfd_pages", "write_sfd_draft", "validate_sfd"] {
            assert!(tools.iter().any(|t| t["name"] == name));
            let result = backend.call_tool(name, &json!({})).await;
            assert!(!matches!(
                result,
                Err(crate::error::McpError::UnknownTool(_))
            ));
        }
    }

    #[tokio::test]
    async fn full_catalog_is_explicit_and_hidden_tools_are_rejected() {
        let mut backend = LocalBackend::new();
        let request = make_request("tools/call", json!({"name": "rename", "arguments": {}}));
        let response = handle_request(&request, &mut backend).await;
        assert_eq!(response.error.unwrap().message, "Unknown tool: rename");
        backend = backend.with_all_tools(true);
        let response = handle_request(&make_request("tools/list", json!({})), &mut backend).await;
        assert_eq!(
            response.result.unwrap()["tools"].as_array().unwrap().len(),
            28
        );
        let response = handle_request(&request, &mut backend).await;
        assert_ne!(response.error.unwrap().message, "Unknown tool: rename");
    }

    #[tokio::test]
    async fn every_profile_dispatches_each_published_tool() {
        for (all_tools, sfd_tools, count) in [
            (false, false, 8),
            (false, true, 11),
            (true, false, 28),
            (true, true, 31),
        ] {
            let mut backend = LocalBackend::new()
                .with_all_tools(all_tools)
                .with_sfd_tools(sfd_tools);
            let response =
                handle_request(&make_request("tools/list", json!({})), &mut backend).await;
            let catalogue = response.result.unwrap();
            let tools = catalogue["tools"].as_array().unwrap();
            assert_eq!(tools.len(), count);
            for tool in tools {
                let name = tool["name"].as_str().unwrap();
                let response = handle_request(
                    &make_request("tools/call", json!({"name": name, "arguments": {}})),
                    &mut backend,
                )
                .await;
                // Missing arguments/repository are legitimate here; an absent
                // dispatcher arm or a contradictory profile is not.
                if let Some(error) = response.error {
                    assert_ne!(error.message, format!("Unknown tool: {name}"));
                }
            }
        }
    }

    #[tokio::test]
    async fn test_handle_resources_list() {
        let mut backend = LocalBackend::new();
        let req = make_request("resources/list", json!({}));
        let resp = handle_request(&req, &mut backend).await;
        assert!(resp.result.is_some());
    }

    #[tokio::test]
    async fn test_handle_prompts_list() {
        let mut backend = LocalBackend::new();
        let req = make_request("prompts/list", json!({}));
        let resp = handle_request(&req, &mut backend).await;
        let result = resp.result.unwrap();
        let prompts = result["prompts"].as_array().unwrap();
        assert_eq!(prompts.len(), 6);
    }

    #[tokio::test]
    async fn test_handle_unknown_method() {
        let mut backend = LocalBackend::new();
        let req = make_request("unknown/method", json!({}));
        let resp = handle_request(&req, &mut backend).await;
        assert!(resp.error.is_some());
        assert_eq!(resp.error.unwrap().code, -32601);
    }

    /// Every tool failure must arrive with a machine-readable code and a hint,
    /// not only a sentence of English.
    #[tokio::test]
    async fn test_tool_errors_carry_a_structured_payload() {
        let mut backend = LocalBackend::new();

        let unknown = handle_request(
            &make_request(
                "tools/call",
                json!({"name": "no_such_tool", "arguments": {}}),
            ),
            &mut backend,
        )
        .await;
        let error = unknown.error.expect("unknown tool must fail");
        let data = error.data.expect("error must carry data");
        assert_eq!(data["code"], "UNKNOWN_TOOL");
        assert_eq!(data["tool"], "no_such_tool");
        assert!(data["hint"].as_str().unwrap().contains("tools/list"));

        let bad_args = handle_request(
            &make_request(
                "tools/call",
                json!({"name": "context", "arguments": {"repo": "whatever"}}),
            ),
            &mut backend,
        )
        .await;
        let error = bad_args.error.expect("missing 'name' must fail");
        let data = error.data.expect("error must carry data");
        assert_eq!(data["code"], "INVALID_ARGUMENTS");
        assert_eq!(data["tool"], "context");
        assert!(!data["message"].as_str().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_handle_ping() {
        let mut backend = LocalBackend::new();
        let req = make_request("ping", json!({}));
        let resp = handle_request(&req, &mut backend).await;
        assert!(resp.result.is_some());
    }

    #[tokio::test]
    async fn test_handle_resource_read() {
        let mut backend = LocalBackend::new();
        let req = make_request("resources/read", json!({"uri": "code-explorer://version"}));
        let resp = handle_request(&req, &mut backend).await;
        assert!(resp.result.is_some());
    }

    #[tokio::test]
    async fn test_handle_prompt_get() {
        let mut backend = LocalBackend::new();
        let req = make_request(
            "prompts/get",
            json!({
                "name": "detect_impact",
                "arguments": {"target": "UserService"}
            }),
        );
        let resp = handle_request(&req, &mut backend).await;
        assert!(resp.result.is_some());
    }
}
