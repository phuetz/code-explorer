//! External service call detection (platform registrations, WebAPI clients and WCF).

use once_cell::sync::Lazy;
use regex::Regex;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Query, QueryCursor};

use super::types::ExternalServiceCall;

/// new XxxClient(httpClient) -- WebAPI client instantiation
static RE_WEBAPI_CLIENT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"new\s+(\w+Client)\s*\("#).expect("regex"));

/// Target-typed creation, possibly spanning lines:
/// `DropboxClient CreateClient(...) =>\n    new(...)` or `GoogleDriveClient _drive = new(...)`.
static RE_TARGET_TYPED_CLIENT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"\b(\w+Client)\s+\w+\s*(?:\([^()]*\)\s*=>|=)\s*new\s*\("#).expect("regex")
});

/// client.XxxAsync(...).GetAwaiter -- async WebAPI method call with GetAwaiter pattern
static RE_CLIENT_METHOD_GETAWAITER: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(\w+)\.\s*(\w+Async)\s*\([^)]*\)\s*\.GetAwaiter"#).expect("regex"));

/// WCF service reference calls: new XxxSvc() or new XxxService() or new XxxWS()
static RE_WCF_CALL: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"new\s+(\w+(?:Svc|WS))\s*\("#).expect("regex"));

const PLATFORM_REGISTRATIONS: &[(&str, &str, &str)] = &[
    ("AddAzureKeyVault", "Azure Key Vault", "Azure"),
    ("UseSqlServer", "SQL Server", "Database"),
    ("UseSqlite", "SQLite", "Database"),
    ("UseNpgsql", "PostgreSQL", "Database"),
    ("UseMySql", "MySQL", "Database"),
    ("UseMySQL", "MySQL", "Database"),
    ("UseOracle", "Oracle", "Database"),
    ("UseCosmos", "Azure Cosmos DB", "Database"),
    ("UseInMemoryDatabase", "EF Core InMemory", "Database"),
];

static PLATFORM_CALLS: Lazy<Query> = Lazy::new(|| {
    Query::new(
        &tree_sitter_c_sharp::LANGUAGE.into(),
        "(invocation_expression function: (member_access_expression
            name: [(identifier) @method (generic_name (identifier) @method)]))",
    )
    .expect("C# platform invocation query")
});

/// Protocol of the well-known .NET transport clients that `new XxxClient(`
/// also matches. They talk to a server, but not over a web API, and calling
/// them "WebAPI" misdescribes the integration.
fn transport_client_type(client_class: &str) -> Option<&'static str> {
    match client_class {
        "TcpClient" | "UdpClient" => Some("Socket TCP/UDP"),
        "SftpClient" | "ScpClient" | "SshClient" => Some("SSH/SFTP"),
        "FtpClient" | "AsyncFtpClient" => Some("FTP"),
        "SmtpClient" | "ImapClient" | "Pop3Client" => Some("SMTP"),
        _ => None,
    }
}

/// Detect platform registrations and external service calls from C# source code.
pub fn extract_external_service_calls(source: &str) -> Vec<ExternalServiceCall> {
    let mut results = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (line_idx, line) in source.lines().enumerate() {
        let line_number = (line_idx + 1) as u32;

        // --- WebAPI client instantiation: new AcmeClient(httpClient) ---
        for cap in RE_WEBAPI_CLIENT.captures_iter(line) {
            let client_class = cap
                .get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            // Skip generic "HttpClient" -- that's the transport, not an API client
            if client_class == "HttpClient" || client_class == "WebClient" {
                continue;
            }
            let key = format!("WebAPI:{}:{}", client_class, line_number);
            if seen.insert(key) {
                let service_type = transport_client_type(&client_class).unwrap_or("WebAPI");
                results.push(ExternalServiceCall {
                    service_type: service_type.to_string(),
                    client_class,
                    method_name: None,
                    line_number,
                });
            }
        }

        // --- Async method call with GetAwaiter: variable.XxxAsync(...).GetAwaiter ---
        for cap in RE_CLIENT_METHOD_GETAWAITER.captures_iter(line) {
            let _variable = cap.get(1).map(|m| m.as_str()).unwrap_or_default();
            let method_name = cap
                .get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            // Try to find the client class from the variable name by looking backwards
            // (or infer from the method name pattern)
            let key = format!("WebAPI_call:{}:{}", method_name, line_number);
            if seen.insert(key) {
                // Try to find a client class from a `new XxxClient` in nearby context
                let search_start = line_idx.saturating_sub(30);
                let context: String = source
                    .lines()
                    .skip(search_start)
                    .take(line_idx - search_start + 1)
                    .collect::<Vec<&str>>()
                    .join("\n");

                let client_class = RE_WEBAPI_CLIENT
                    .captures_iter(&context)
                    .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
                    .filter(|name| name != "HttpClient" && name != "WebClient")
                    .last();
                // Without a client in sight this is just an async call made
                // synchronous, not evidence of an integration: do not invent one.
                let Some(client_class) = client_class else {
                    continue;
                };

                results.push(ExternalServiceCall {
                    service_type: "WebAPI".to_string(),
                    client_class,
                    method_name: Some(method_name),
                    line_number,
                });
            }
        }

        // --- WCF service calls: new LegacySvc(), new IntegrationWS() ---
        for cap in RE_WCF_CALL.captures_iter(line) {
            let client_class = cap
                .get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            let key = format!("WCF:{}:{}", client_class, line_number);
            if seen.insert(key) {
                results.push(ExternalServiceCall {
                    service_type: "WCF".to_string(),
                    client_class,
                    method_name: None,
                    line_number,
                });
            }
        }
    }

    // --- Target-typed creation: `XxxClient Create(...) => new(...)` ---
    for cap in RE_TARGET_TYPED_CLIENT.captures_iter(source) {
        let (Some(whole), Some(class)) = (cap.get(0), cap.get(1)) else {
            continue;
        };
        let client_class = class.as_str().to_string();
        if client_class == "HttpClient" || client_class == "WebClient" {
            continue;
        }
        // Line of the `new(`, i.e. of the end of the match.
        let line_number = source[..whole.end()].matches('\n').count() as u32 + 1;
        let key = format!("WebAPI:{}:{}", client_class, line_number);
        if seen.insert(key) {
            let service_type = transport_client_type(&client_class).unwrap_or("WebAPI");
            results.push(ExternalServiceCall {
                service_type: service_type.to_string(),
                client_class,
                method_name: None,
                line_number,
            });
        }
    }

    if PLATFORM_REGISTRATIONS
        .iter()
        .any(|(method, _, _)| source.contains(method))
    {
        extract_platform_registrations(source, &mut results);
    }
    results
}

fn extract_platform_registrations(source: &str, calls: &mut Vec<ExternalServiceCall>) {
    let Some(tree) = super::parse_csharp(source) else {
        return;
    };
    let mut seen = std::collections::HashSet::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.captures(&PLATFORM_CALLS, tree.root_node(), source.as_bytes());
    while let Some((matched, capture)) = matches.next() {
        let method = matched.captures[*capture].node;
        let name = &source[method.byte_range()];
        let Some((_, service, kind)) = PLATFORM_REGISTRATIONS
            .iter()
            .find(|(method, _, _)| *method == name)
        else {
            continue;
        };
        let line_number = method.start_position().row as u32 + 1;
        if seen.insert((*service, line_number)) {
            calls.push(ExternalServiceCall {
                service_type: kind.to_string(),
                client_class: service.to_string(),
                method_name: Some(name.to_string()),
                line_number,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_registrations_name_the_service_they_use() {
        let source = r#"builder.Configuration.AddAzureKeyVault(vault, credential);
services.AddDbContext<CatalogContext>(c => c.UseNpgsql(connection));
options.UseSqlite
    ("Data Source=catalog.db");
options.UseInMemoryDatabase("Catalog");
// options.UseOracle(neverCalled);
var documentation = "options.UseMySql(connection)";
"#;
        let calls = extract_external_service_calls(source);
        let services: Vec<_> = calls
            .iter()
            .map(|call| {
                (
                    call.client_class.as_str(),
                    call.service_type.as_str(),
                    call.line_number,
                )
            })
            .collect();
        assert_eq!(
            services,
            [
                ("Azure Key Vault", "Azure", 1),
                ("PostgreSQL", "Database", 2),
                ("SQLite", "Database", 3),
                ("EF Core InMemory", "Database", 5),
            ]
        );
    }

    #[test]
    fn test_extract_external_service_calls() {
        let source = r#"
var customerClient = new AcmeClient(httpClient);
var result = customerClient.CustomersGetAsync(orgId, id, token).GetAwaiter().GetResult();
var partnerClient = new PartnerClient(httpClient);
var members = partnerClient.MembersGetAsync(id).GetAwaiter().GetResult();
"#;
        let calls = extract_external_service_calls(source);
        assert!(
            calls.len() >= 2,
            "Expected at least 2 external service calls, got {}",
            calls.len()
        );
        assert!(calls.iter().any(|c| c.client_class == "AcmeClient"));
        assert!(calls.iter().any(|c| c.client_class == "PartnerClient"));
    }

    #[test]
    fn test_extract_wcf_service_calls() {
        let source = r#"
var svc = new LegacySvc();
var ws = new IntegrationWS();
"#;
        let calls = extract_external_service_calls(source);
        assert_eq!(calls.len(), 2);
        assert!(calls
            .iter()
            .any(|c| c.client_class == "LegacySvc" && c.service_type == "WCF"));
        assert!(calls
            .iter()
            .any(|c| c.client_class == "IntegrationWS" && c.service_type == "WCF"));
    }

    /// NexusFile's docs listed `TcpClient`, `UdpClient`, `SftpClient` and
    /// `AsyncFtpClient` as "WebAPI" integrations: a raw socket or an SFTP
    /// session is not a web API.
    #[test]
    fn transport_clients_are_typed_by_their_protocol_not_as_webapi() {
        let source = r#"
using var tcp = new TcpClient();
var udp = new UdpClient(port);
using var sftp = new SftpClient(host, user, password);
var ftp = new AsyncFtpClient(host);
var smtp = new SmtpClient(server);
var s3 = new AmazonS3Client(credentials);
"#;
        let calls = extract_external_service_calls(source);
        let type_of = |name: &str| {
            calls
                .iter()
                .find(|c| c.client_class == name)
                .map(|c| c.service_type.as_str())
                .unwrap_or("absent")
        };
        assert_eq!(type_of("TcpClient"), "Socket TCP/UDP");
        assert_eq!(type_of("UdpClient"), "Socket TCP/UDP");
        assert_eq!(type_of("SftpClient"), "SSH/SFTP");
        assert_eq!(type_of("AsyncFtpClient"), "FTP");
        assert_eq!(type_of("SmtpClient"), "SMTP");
        assert_eq!(type_of("AmazonS3Client"), "WebAPI");
    }

    /// NexusFile creates its Dropbox, Google Drive and OneDrive clients with
    /// target-typed `new(...)`; `new XxxClient(` only matched in the tests, so
    /// once tests were excluded those real integrations vanished from the docs.
    #[test]
    fn target_typed_client_creation_is_detected() {
        let source = r#"
public sealed class DropboxConnections : CloudAccountConnections<DropboxClient>
{
    private readonly ConcurrentDictionary<string, ISftpClient> _connections = new();
    private static readonly HttpClient MetadataHttpClient = new() { Timeout = TimeSpan.FromSeconds(10) };
    private readonly GoogleDriveClient _drive = new(tokens);

    protected override DropboxClient CreateClient(IAccessTokenSource tokens) =>
        new(tokens, Handler);
}
"#;
        let calls = extract_external_service_calls(source);
        let mut names: Vec<&str> = calls.iter().map(|c| c.client_class.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names, vec!["DropboxClient", "GoogleDriveClient"]);
        let dropbox = calls
            .iter()
            .find(|c| c.client_class == "DropboxClient")
            .unwrap();
        assert_eq!(dropbox.service_type, "WebAPI");
        assert_eq!(dropbox.line_number, 9, "line of the `new(` that creates it");
    }

    /// `.GetAwaiter()` on any async call was reported as a WebAPI call; with
    /// no `new XxxClient(` in sight the client was named "UnknownClient", and
    /// NexusFile's docs listed that invented name among its integrations.
    #[test]
    fn async_calls_without_a_known_client_are_not_integrations() {
        let source = r#"
var tree = loader.LoadChildrenAsync(path).GetAwaiter().GetResult();
"#;
        let calls = extract_external_service_calls(source);
        assert!(
            calls.iter().all(|c| c.client_class != "UnknownClient"),
            "invented client: {:?}",
            calls.iter().map(|c| &c.client_class).collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_extract_no_external_calls() {
        let source = r#"
public class PlainService {
    private readonly HttpClient _httpClient;
    public void DoWork() {
        var client = new HttpClient();
    }
}
"#;
        let calls = extract_external_service_calls(source);
        // HttpClient itself should NOT be detected as an external service
        assert!(calls.iter().all(|c| c.client_class != "HttpClient"));
    }
}
