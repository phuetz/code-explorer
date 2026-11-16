//! Provider adapters: OpenAI Chat Completions (also Gemini/Ollama) and Anthropic Messages.
use super::{delta, Events};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Provider {
    pub id: String,
    #[serde(default = "default_api")]
    pub api: String,
    pub base_url: String,
    pub model: String,
    pub api_key_env: Option<String>,
    #[serde(default = "default_tokens")]
    pub max_tokens: u32,
    pub reasoning_effort: Option<String>,
    pub token_parameter: Option<String>,
    pub temperature: Option<f64>,
    pub presence_penalty: Option<f64>,
}
fn default_api() -> String {
    "openai".into()
}
fn default_tokens() -> u32 {
    2048
}
impl Provider {
    pub fn ollama() -> Self {
        Self {
            id: "ollama".into(),
            api: "openai".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "qwen3:4b-instruct".into(),
            api_key_env: None,
            max_tokens: 4096,
            reasoning_effort: None,
            token_parameter: None,
            temperature: Some(0.1),
            presence_penalty: Some(0.0),
        }
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.id.is_empty() && !self.model.is_empty(),
            "Provider id and model required"
        );
        anyhow::ensure!(
            self.model.trim() == self.model
                && self.model.len() <= 160
                && !["MODELE_", "VOTRE_", "YOUR_"]
                    .iter()
                    .any(|prefix| self.model.starts_with(prefix)),
            "Replace the placeholder with an installed or provider-supported model id"
        );
        anyhow::ensure!(
            matches!(self.api.as_str(), "openai" | "anthropic"),
            "Unknown provider API"
        );
        anyhow::ensure!(
            self.max_tokens > 0 && self.max_tokens <= 32_768,
            "max_tokens must be 1..32768"
        );
        anyhow::ensure!(
            self.token_parameter.as_deref().map_or(true, |v| matches!(
                v,
                "max_tokens" | "max_completion_tokens"
            )),
            "Unknown token_parameter"
        );
        anyhow::ensure!(
            self.temperature.map_or(true, |v| (0.0..=2.0).contains(&v))
                && self
                    .presence_penalty
                    .map_or(true, |v| (-2.0..=2.0).contains(&v)),
            "Invalid sampling parameters"
        );
        let url = reqwest::Url::parse(&self.base_url)?;
        let loopback = url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        anyhow::ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && loopback),
            "Provider URL requires HTTPS (HTTP allowed only on loopback)"
        );
        anyhow::ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Credentials, query and fragment forbidden in provider URL"
        );
        Ok(())
    }
    pub fn key_available(&self) -> bool {
        self.api_key_env
            .as_ref()
            .is_none_or(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()))
    }
}
#[derive(Default)]
pub(super) struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}
impl ToolCall {
    pub fn as_openai(&self) -> Value {
        json!({"id":self.id,"type":"function","function":{"name":self.name,"arguments":self.arguments}})
    }
}
#[derive(Default)]
pub(super) struct Turn {
    pub text: String,
    pub calls: Vec<ToolCall>,
}

fn request_body(
    provider: &Provider,
    messages: &[Value],
    tools: &[Value],
    force_tool: Option<&str>,
) -> Value {
    if provider.api == "anthropic" {
        let mut converted = Vec::new();
        for msg in &messages[1..] {
            let role = msg["role"].as_str().unwrap_or("user");
            if role == "tool" {
                let block = json!({"type":"tool_result","tool_use_id":msg["tool_call_id"],"content":msg["content"]});
                // Parallel tool results must be in the same following user message.
                if let Some(previous) = converted
                    .last_mut()
                    .filter(|v: &&mut Value| v["role"] == "user" && v["content"].is_array())
                {
                    previous["content"].as_array_mut().unwrap().push(block);
                } else {
                    converted.push(json!({"role":"user","content":[block]}));
                }
            } else if let Some(calls) = msg["tool_calls"].as_array() {
                let mut blocks = Vec::new();
                if let Some(text) = msg["content"].as_str().filter(|s| !s.is_empty()) {
                    blocks.push(json!({"type":"text","text":text}));
                }
                for call in calls {
                    let input: Value = serde_json::from_str(
                        call["function"]["arguments"].as_str().unwrap_or("{}"),
                    )
                    .unwrap_or(json!({}));
                    blocks.push(json!({"type":"tool_use","id":call["id"],"name":call["function"]["name"],"input":input}));
                }
                converted.push(json!({"role":"assistant","content":blocks}));
            } else {
                converted.push(msg.clone());
            }
        }
        let mut body = json!({"model":provider.model,"max_tokens":provider.max_tokens,"stream":true,"system":messages[0]["content"],"messages":converted});
        if !tools.is_empty() {
            body["tools"] = json!(tools.iter().map(|t|json!({"name":t["function"]["name"],"description":t["function"]["description"],"input_schema":t["function"]["parameters"]})).collect::<Vec<_>>());
        }
        if !tools.is_empty() {
            if let Some(name) = force_tool {
                body["tool_choice"] = if name == "any" {
                    json!({"type":"any"})
                } else {
                    json!({"type":"tool","name":name})
                };
            }
        }
        body
    } else {
        let mut body = json!({"model":provider.model,"messages":messages,"stream":true});
        body[provider.token_parameter.as_deref().unwrap_or("max_tokens")] =
            json!(provider.max_tokens);
        if !tools.is_empty() {
            body["tools"] = json!(tools);
        }
        if !tools.is_empty() {
            if let Some(name) = force_tool {
                body["tool_choice"] = if name == "any" {
                    json!("required")
                } else {
                    json!({"type":"function","function":{"name":name}})
                };
            }
        }
        if let Some(value) = provider.temperature {
            code_explorer_core::llm::compat::apply_temperature(
                &mut body,
                &provider.base_url,
                &provider.model,
                Some(value),
                value,
            );
        }
        if let Some(value) = provider.presence_penalty {
            body["presence_penalty"] = json!(value);
        }
        if let Some(effort) = &provider.reasoning_effort {
            body["reasoning_effort"] = json!(effort);
        }
        body
    }
}

pub(super) async fn completion(
    client: &reqwest::Client,
    provider: &Provider,
    messages: &[Value],
    tools: &[Value],
    force_tool: Option<&str>,
    tx: &Events,
    source_verified: bool,
) -> anyhow::Result<Turn> {
    let key = match &provider.api_key_env {
        Some(name) => Some(
            std::env::var(name)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("Clé fournisseur absente sur le serveur"))?,
        ),
        None => None,
    };
    let native = provider.api == "anthropic";
    let url = format!(
        "{}/{}",
        provider.base_url.trim_end_matches('/'),
        if native {
            "messages"
        } else {
            "chat/completions"
        }
    );
    let mut request = client
        .post(url)
        .json(&request_body(provider, messages, tools, force_tool));
    if native {
        request = request.header("anthropic-version", "2023-06-01");
        if let Some(key) = key {
            request = request.header("x-api-key", key);
        }
    } else if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    // Provider bodies and network errors can contain credentials/URLs: never relay them.
    let response = request
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Fournisseur injoignable ou délai dépassé"))?;
    anyhow::ensure!(
        response.status().is_success(),
        "Fournisseur : HTTP {}",
        response.status().as_u16()
    );
    let mut stream = response.bytes_stream();
    let mut parser = SseParser::default();
    let mut turn = Turn::default();
    let mut calls = BTreeMap::<u64, ToolCall>::new();
    let mut complete = false;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| anyhow::anyhow!("Flux fournisseur interrompu"))?;
        for data in parser.push(&chunk)? {
            if data == "[DONE]" {
                complete = true;
                break;
            }
            let value: Value = serde_json::from_str(&data)
                .map_err(|_| anyhow::anyhow!("Flux fournisseur JSON invalide"))?;
            anyhow::ensure!(
                value.get("error").is_none() && value["type"] != "error",
                "Erreur dans le flux fournisseur"
            );
            let text = if native {
                if value["type"] == "message_stop" {
                    complete = true;
                }
                if value["delta"]["stop_reason"] == "max_tokens" {
                    anyhow::bail!("Réponse tronquée : augmenter max_tokens côté serveur");
                }
                let index = value["index"].as_u64().unwrap_or(0);
                if value["type"] == "content_block_start"
                    && value["content_block"]["type"] == "tool_use"
                {
                    let block = &value["content_block"];
                    calls.insert(
                        index,
                        ToolCall {
                            id: block["id"].as_str().unwrap_or("").into(),
                            name: block["name"].as_str().unwrap_or("").into(),
                            arguments: String::new(),
                        },
                    );
                }
                if value["delta"]["type"] == "input_json_delta" {
                    calls
                        .entry(index)
                        .or_default()
                        .arguments
                        .push_str(value["delta"]["partial_json"].as_str().unwrap_or(""));
                }
                value["delta"]["text"].as_str().unwrap_or("")
            } else {
                anyhow::ensure!(
                    value["choices"][0]["finish_reason"] != "length",
                    "Réponse tronquée : augmenter max_tokens côté serveur"
                );
                let d = &value["choices"][0]["delta"];
                if let Some(parts) = d["tool_calls"].as_array() {
                    for part in parts {
                        let call = calls
                            .entry(part["index"].as_u64().unwrap_or(0))
                            .or_default();
                        if let Some(id) = part["id"].as_str() {
                            call.id.push_str(id);
                        }
                        if let Some(name) = part["function"]["name"].as_str() {
                            call.name.push_str(name);
                        }
                        if let Some(args) = part["function"]["arguments"].as_str() {
                            call.arguments.push_str(args);
                        }
                    }
                }
                d["content"].as_str().unwrap_or("")
            };
            if !text.is_empty() {
                turn.text.push_str(text);
                if source_verified {
                    delta(tx, text).await?;
                }
            }
            anyhow::ensure!(
                calls.len() <= 8
                    && calls.values().all(|c| c.arguments.len() <= 32_000)
                    && turn.text.len() <= 256_000,
                "Réponse fournisseur trop volumineuse"
            );
        }
        if complete {
            break;
        }
    }
    anyhow::ensure!(complete, "Flux fournisseur terminé sans marqueur de fin");
    turn.calls = calls.into_values().collect();
    for call in &mut turn.calls {
        anyhow::ensure!(
            !call.id.is_empty() && !call.name.is_empty(),
            "Appel d'outil incomplet"
        );
        if call.arguments.is_empty() {
            call.arguments = "{}".into();
        }
    }
    Ok(turn)
}

/// Byte framing preserves UTF-8 split across TCP chunks, CRLF and multiline data.
#[derive(Default)]
struct SseParser {
    buffer: Vec<u8>,
    lines: Vec<String>,
}
impl SseParser {
    fn push(&mut self, chunk: &[u8]) -> anyhow::Result<Vec<String>> {
        self.buffer.extend_from_slice(chunk);
        anyhow::ensure!(
            self.buffer.len() <= 2 * 1024 * 1024,
            "Événement SSE trop volumineux"
        );
        let mut events = Vec::new();
        while let Some(pos) = self.buffer.iter().position(|b| *b == b'\n') {
            let bytes: Vec<u8> = self.buffer.drain(..=pos).collect();
            let line = std::str::from_utf8(&bytes)?.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !self.lines.is_empty() {
                    events.push(self.lines.join("\n"));
                    self.lines.clear();
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                self.lines
                    .push(data.strip_prefix(' ').unwrap_or(data).to_string());
            }
            anyhow::ensure!(
                self.lines.iter().map(String::len).sum::<usize>() <= 2 * 1024 * 1024,
                "Événement SSE trop volumineux"
            );
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_utf8_crlf_and_multiline() {
        let mut parser = SseParser::default();
        let mut events = Vec::new();
        for b in "event: message\r\ndata: élève\r\ndata: suite\r\n\r\n:ping\n\ndata: [DONE]\n\n"
            .as_bytes()
        {
            events.extend(parser.push(&[*b]).unwrap());
        }
        assert_eq!(events, vec!["élève\nsuite", "[DONE]"]);
    }
    #[test]
    fn anthropic_tool_roundtrip() {
        let mut provider = Provider::ollama();
        provider.api = "anthropic".into();
        let body = request_body(
            &provider,
            &[
                json!({"role":"system","content":"rules"}),
                json!({"role":"assistant","content":"","tool_calls":[{"id":"a","function":{"name":"query","arguments":"{\"query\":\"route\"}"}},{"id":"b","function":{"name":"context","arguments":"{}"}}]}),
                json!({"role":"tool","tool_call_id":"a","content":"found"}),
                json!({"role":"tool","tool_call_id":"b","content":"context"}),
            ],
            &[],
            None,
        );
        assert_eq!(body["messages"][0]["content"][0]["input"]["query"], "route");
        assert_eq!(body["messages"][1]["content"].as_array().unwrap().len(), 2);
        assert_eq!(body["system"], "rules");
    }
    #[test]
    fn endpoints_and_secret_free_config() {
        let mut p = Provider::ollama();
        assert!(p.validate().is_ok());
        for url in [
            "http://remote.test/v1",
            "https://user:secret@example.com/v1",
            "https://example.com?key=secret",
            "file:///tmp/test",
        ] {
            p.base_url = url.into();
            assert!(p.validate().is_err());
        }
        assert!(serde_json::from_value::<Provider>(
            json!({"id":"x","model":"m","base_url":"https://a.test","api_key":"secret"})
        )
        .is_err());
    }

    #[test]
    fn ollama_defaults_are_portable_and_placeholders_fail_early() {
        let mut provider = Provider::ollama();
        for model in ["qwen3:4b-instruct", "another-installed-model"] {
            provider.model = model.into();
            assert!(request_body(&provider, &[], &[], None)
                .get("reasoning_effort")
                .is_none());
        }
        for model in ["MODELE_ANTHROPIC", "VOTRE_MODELE", "YOUR_MODEL"] {
            provider.model = model.into();
            assert!(provider.validate().is_err(), "{model}");
        }
    }
}

#[cfg(test)]
mod haiku_regression {
    use super::*;
    #[test]
    fn haiku_request_omits_configured_temperature() {
        let mut provider = Provider::ollama();
        provider.model = "claude-haiku-5-5".into();
        let body = request_body(
            &provider,
            &[
                json!({"role":"system","content":"Test"}),
                json!({"role":"user","content":"Hello"}),
            ],
            &[],
            None,
        );
        assert!(
            body.get("temperature").is_none(),
            "Haiku rejects temperature: {body}"
        );
    }
}
