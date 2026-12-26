//! Translation through any OpenAI-compatible chat endpoint: Ollama, LM Studio,
//! llama-server, vLLM and the like. The model is whatever that server runs.

use std::io::{BufRead, BufReader};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use kikoeru_core::config::EngineSpec;
use kikoeru_core::registry::BuildContext;
use kikoeru_core::translate::{ChatMessage, TranslateRequest, Translator, chat_prompt};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    /// Base of the API, up to and including `/v1`.
    base_url: String,
    model: String,
    api_key: Option<String>,
    #[serde(flatten)]
    sampling: Sampling,
}

/// Generation settings shared by every chat-based translator.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Sampling {
    pub temperature: f32,
    /// Upper bound on the length of one translated line.
    pub max_tokens: u32,
}

impl Default for Sampling {
    fn default() -> Self {
        Self {
            temperature: 0.0,
            max_tokens: 400,
        }
    }
}

pub fn build(spec: &EngineSpec, _ctx: &BuildContext<'_>) -> Result<Box<dyn Translator>> {
    let params: Params = spec.params()?;
    Ok(Box::new(ChatClient::new(
        &params.base_url,
        &params.model,
        params.api_key,
        params.sampling,
    )))
}

pub struct ChatClient {
    agent: ureq::Agent,
    url: String,
    model: String,
    api_key: Option<String>,
    sampling: Sampling,
}

impl ChatClient {
    pub fn new(base_url: &str, model: &str, api_key: Option<String>, sampling: Sampling) -> Self {
        let agent = ureq::Agent::config_builder()
            // Error bodies explain what went wrong; read them instead of failing on status.
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .build()
            .new_agent();
        Self {
            agent,
            url: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            model: model.to_string(),
            api_key,
            sampling,
        }
    }

    /// Runs one completion, streaming. `on_delta` gets the visible answer so far.
    pub fn complete(
        &self,
        messages: &[ChatMessage],
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<String> {
        let body = json!({
            "model": self.model,
            "messages": messages
                .iter()
                .map(|m| json!({ "role": m.role.as_str(), "content": m.content }))
                .collect::<Vec<_>>(),
            "temperature": self.sampling.temperature,
            "max_tokens": self.sampling.max_tokens,
            "stream": true,
        });
        let mut request = self.agent.post(&self.url);
        if let Some(key) = &self.api_key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let mut response = request
            .send_json(&body)
            .with_context(|| format!("cannot reach {}", self.url))?;
        if !response.status().is_success() {
            let detail = response.body_mut().read_to_string().unwrap_or_default();
            bail!(
                "{} answered {}: {}",
                self.url,
                response.status(),
                detail.trim()
            );
        }

        let mut answer = String::new();
        for line in BufReader::new(response.into_body().into_reader()).lines() {
            let line = line.context("connection lost while receiving the translation")?;
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }
            let chunk: Value = serde_json::from_str(data)
                .with_context(|| format!("unexpected reply from {}: {data}", self.url))?;
            if let Some(message) = chunk["error"]["message"].as_str() {
                bail!("{} reported: {message}", self.url);
            }
            if let Some(piece) = chunk["choices"][0]["delta"]["content"].as_str()
                && !piece.is_empty()
            {
                answer.push_str(piece);
                let visible = visible_answer(&answer);
                if !visible.is_empty() {
                    on_delta(visible);
                }
            }
        }
        Ok(visible_answer(&answer).to_string())
    }
}

impl Translator for ChatClient {
    fn translate(
        &mut self,
        req: &TranslateRequest<'_>,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<String> {
        self.complete(&chat_prompt(req), on_delta)
    }
}

/// The answer without a reasoning model's `<think>…</think>` preamble.
/// While the preamble is still being generated there is nothing to show.
fn visible_answer(raw: &str) -> &str {
    let text = raw.trim_start();
    if !text.starts_with("<think>") {
        return text.trim_end();
    }
    match text.split_once("</think>") {
        Some((_, answer)) => answer.trim(),
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use kikoeru_core::translate::Role;

    use super::*;

    /// Serves one canned HTTP response and returns the request it received.
    fn serve_once(response: String) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            // Read headers, then the body announced by Content-Length.
            loop {
                let n = stream.read(&mut buf).unwrap();
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (base, handle)
    }

    fn sse(events: &[&str]) -> String {
        let body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    fn user(text: &str) -> Vec<ChatMessage> {
        vec![ChatMessage {
            role: Role::User,
            content: text.into(),
        }]
    }

    #[test]
    fn streams_the_answer_and_sends_the_expected_request() {
        let (base, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"role":"assistant","content":""}}]}"#,
            r#"{"choices":[{"delta":{"content":"안녕"}}]}"#,
            r#"{"choices":[{"delta":{"content":"하세요"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ]));
        let client = ChatClient::new(
            &base,
            "test-model",
            Some("secret".into()),
            Sampling::default(),
        );
        let mut deltas = Vec::new();
        let answer = client
            .complete(&user("Hello"), &mut |d| deltas.push(d.to_string()))
            .unwrap();

        assert_eq!(answer, "안녕하세요");
        assert_eq!(deltas, ["안녕", "안녕하세요"]);
        let request = server.join().unwrap();
        assert!(
            request.starts_with("POST /v1/chat/completions "),
            "{request}"
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer secret")
        );
        let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "Hello");
    }

    #[test]
    fn hides_reasoning_preambles() {
        let (base, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"content":"<think>hmm"}}]}"#,
            r#"{"choices":[{"delta":{"content":" ok</think>\n\n번역"}}]}"#,
            "[DONE]",
        ]));
        let client = ChatClient::new(&base, "m", None, Sampling::default());
        let mut deltas = Vec::new();
        let answer = client
            .complete(&user("x"), &mut |d| deltas.push(d.to_string()))
            .unwrap();
        server.join().unwrap();
        assert_eq!(answer, "번역");
        assert_eq!(deltas, ["번역"]);
    }

    #[test]
    fn server_errors_are_reported_with_their_explanation() {
        let body = r#"{"error":{"message":"model not found"}}"#;
        let (base, server) = serve_once(format!(
            "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ));
        let client = ChatClient::new(&base, "m", None, Sampling::default());
        let err = client.complete(&user("x"), &mut |_| {}).unwrap_err();
        server.join().unwrap();
        let message = format!("{err:#}");
        assert!(
            message.contains("404") && message.contains("model not found"),
            "{message}"
        );
    }

    #[test]
    fn an_unreachable_server_is_an_error_not_a_hang() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let client = ChatClient::new(
            &format!("http://127.0.0.1:{port}/v1"),
            "m",
            None,
            Sampling::default(),
        );
        assert!(client.complete(&user("x"), &mut |_| {}).is_err());
    }
}
