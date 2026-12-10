//! MCP over streamable HTTP: initialize, tools/list, tools/call. Replies come as JSON or as SSE.

use crate::auth::Secret;
use crate::error::{ClflError, Code};
use serde_json::{Value, json};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

pub struct McpClient {
	http: reqwest::Client,
	url: String,
	token: Secret,
	session: Option<String>,
	next_id: u64,
	/// Where to refresh the login after a 401, once per request.
	store: Option<crate::store::Store>,
}

pub fn mcp_err(e: McpError) -> ClflError {
	match e {
		McpError::Unauthorized => ClflError::new(Code::NeedsConsent, "unauthorized", "the server rejected the login").next("clfl login"),
		McpError::Scope { scopes, text } => ClflError::new(Code::NeedsConsent, "insufficient_scope", format!("the login does not cover this: {text}"))
			.with("requiredScopes", json!(scopes))
			.next("clfl whoami shows what the login holds; clfl login <scope> asks the account owner for more"),
		McpError::Other(e) => e,
	}
}

/// What a tool call returned, before the lens reads it.
#[derive(Debug, Clone)]
pub struct ToolOut {
	pub is_error: bool,
	pub text: String,
	pub structured: Option<Value>,
}

#[derive(Debug)]
pub enum McpError {
	/// 401: the caller refreshes once and retries.
	Unauthorized,
	/// 403 `insufficient_scope` (RFC 6750): the login is good, a scope is missing. `scopes` is the
	/// header's `scope=`, which lists every scope the request needs (held ones too), not only the missing.
	Scope { scopes: Vec<String>, text: String },
	Other(ClflError),
}

impl From<ClflError> for McpError {
	fn from(e: ClflError) -> Self {
		McpError::Other(e)
	}
}
impl From<reqwest::Error> for McpError {
	fn from(e: reqwest::Error) -> Self {
		McpError::Other(e.into())
	}
}

pub fn http() -> reqwest::Client {
	reqwest::Client::builder()
		.user_agent(concat!("clfl/", env!("CARGO_PKG_VERSION")))
		.timeout(std::time::Duration::from_secs(120))
		.build()
		.expect("http client")
}

/// A 403 that says the token lacks a scope (RFC 6750 `insufficient_scope`, in the
/// `WWW-Authenticate` header or the JSON body): Some(the scopes the header's `scope=` lists).
/// Cloudflare (2026-12-10, live) lists every scope the call needs there, held ones included, so
/// which one is missing comes from the refusal text the lens reads.
pub fn insufficient_scope(www: Option<&str>, body: &str) -> Option<Vec<String>> {
	let header = www.filter(|h| h.contains("insufficient_scope"));
	let in_body = serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("error").and_then(Value::as_str).map(|e| e == "insufficient_scope")).unwrap_or(false);
	if header.is_none() && !in_body {
		return None;
	}
	let re = regex::Regex::new(r#"scope="([^"]+)""#).expect("regex");
	Some(header.and_then(|h| re.captures(h)).map(|c| c[1].split_whitespace().map(String::from).collect()).unwrap_or_default())
}

/// Pick the JSON-RPC reply with `id` out of an SSE body.
pub fn parse_sse(body: &str, id: u64) -> Option<Value> {
	let mut data = String::new();
	let mut found = None;
	let mut flush = |data: &mut String| {
		if !data.is_empty() {
			if let Ok(v) = serde_json::from_str::<Value>(data)
				&& v.get("id").and_then(Value::as_u64) == Some(id) && found.is_none() {
					found = Some(v);
				}
			data.clear();
		}
	};
	for line in body.lines() {
		let line = line.trim_end_matches('\r');
		if line.is_empty() {
			flush(&mut data);
		} else if let Some(d) = line.strip_prefix("data:") {
			if !data.is_empty() {
				data.push('\n');
			}
			data.push_str(d.strip_prefix(' ').unwrap_or(d));
		}
	}
	flush(&mut data);
	found
}

impl McpClient {
	pub fn new(url: &str, token: Secret, store: Option<crate::store::Store>) -> McpClient {
		McpClient { http: http(), url: url.into(), token, session: None, next_id: 0, store }
	}

	/// Another client on the same session and token, for calls side by side; request ids start at
	/// `n` million so they never meet this client's. It does not refresh: the caller's login is fresh.
	pub fn fork(&self, n: u64) -> McpClient {
		McpClient { http: self.http.clone(), url: self.url.clone(), token: self.token.clone(), session: self.session.clone(), next_id: n * 1_000_000, store: None }
	}

	async fn rpc(&mut self, method: &str, params: Option<Value>, notify: bool) -> Result<Option<Value>, McpError> {
		match self.rpc_once(method, params.clone(), notify).await {
			Err(McpError::Unauthorized) if self.store.is_some() => {
				let st = self.store.clone().expect("checked");
				self.token = crate::auth::refresh(&st, Some(&self.token)).await?;
				self.rpc_once(method, params, notify).await
			}
			r => r,
		}
	}

	async fn rpc_once(&mut self, method: &str, params: Option<Value>, notify: bool) -> Result<Option<Value>, McpError> {
		let mut body = json!({"jsonrpc": "2.0", "method": method});
		if let Some(p) = params {
			body["params"] = p;
		}
		let id = if notify {
			None
		} else {
			self.next_id += 1;
			body["id"] = json!(self.next_id);
			Some(self.next_id)
		};
		let mut req = self
			.http
			.post(&self.url)
			.header("Accept", "application/json, text/event-stream")
			.header("Content-Type", "application/json")
			.header("MCP-Protocol-Version", PROTOCOL_VERSION)
			.bearer_auth(self.token.expose())
			.json(&body);
		if let Some(s) = &self.session {
			req = req.header("Mcp-Session-Id", s);
		}
		let r = req.send().await?;
		let status = r.status();
		if status.as_u16() == 401 {
			return Err(McpError::Unauthorized);
		}
		if let Some(s) = r.headers().get("Mcp-Session-Id").and_then(|v| v.to_str().ok()) {
			self.session = Some(s.to_string());
		}
		let www = r.headers().get("WWW-Authenticate").and_then(|v| v.to_str().ok()).map(String::from);
		let sse = r.headers().get("Content-Type").and_then(|v| v.to_str().ok()).is_some_and(|c| c.starts_with("text/event-stream"));
		let text = r.text().await?;
		if !status.is_success() {
			let snippet: String = text.chars().take(300).collect();
			if status.as_u16() == 403
				&& let Some(scope) = insufficient_scope(www.as_deref(), &text) {
					return Err(McpError::Scope { scopes: scope, text: snippet });
				}
			return Err(ClflError::new(Code::Network, "http", format!("the server answered HTTP {} to {method}: {snippet}", status.as_u16())).into());
		}
		let Some(id) = id else { return Ok(None) };
		let v = if sse {
			parse_sse(&text, id).ok_or_else(|| ClflError::new(Code::Network, "protocol", format!("no reply to {method} in the event stream")))?
		} else {
			serde_json::from_str::<Value>(&text).map_err(|e| ClflError::new(Code::Network, "protocol", format!("{method}: not JSON: {e}")))?
		};
		if let Some(e) = v.get("error") {
			return Err(ClflError::new(Code::Refused, "rpc_error", format!("{method}: {e}")).into());
		}
		Ok(Some(v.get("result").cloned().unwrap_or(Value::Null)))
	}

	pub async fn initialize(&mut self) -> Result<Value, McpError> {
		let p = json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "clientInfo": {"name": "clfl", "version": env!("CARGO_PKG_VERSION")}});
		let r = self.rpc("initialize", Some(p), false).await?.unwrap_or(Value::Null);
		self.rpc("notifications/initialized", None, true).await?;
		Ok(r)
	}

	pub async fn list_tools(&mut self) -> Result<Vec<Value>, McpError> {
		let mut out = Vec::new();
		let mut cursor: Option<String> = None;
		loop {
			let p = cursor.as_ref().map(|c| json!({"cursor": c}));
			let r = self.rpc("tools/list", p, false).await?.unwrap_or(Value::Null);
			out.extend(r.get("tools").and_then(Value::as_array).cloned().unwrap_or_default());
			match r.get("nextCursor").and_then(Value::as_str) {
				Some(c) if !c.is_empty() => cursor = Some(c.into()),
				_ => break,
			}
		}
		Ok(out)
	}

	/// The only `tools/call` in clfl. Called by the runner and by lens catalog reads.
	/// A missing scope comes back as a refusal the lens reads (`missingScope`), like a tool's own.
	pub async fn call_tool(&mut self, name: &str, args: &Value) -> Result<ToolOut, McpError> {
		let r = match self.rpc("tools/call", Some(json!({"name": name, "arguments": args})), false).await {
			// one scope named is the missing one; several are what the call needs, and the lens reads
			// the missing one from the text ("needs the billing:read scope")
			Err(McpError::Scope { scopes, text }) => {
				let structured = match scopes.as_slice() {
					[one] => Some(json!({"missingScope": one})),
					[] => None,
					many => Some(json!({"requiredScopes": many})),
				};
				return Ok(ToolOut { is_error: true, text, structured });
			}
			r => r?.unwrap_or(Value::Null),
		};
		let text = r
			.get("content")
			.and_then(Value::as_array)
			.map(|a| a.iter().filter_map(|c| c.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"))
			.unwrap_or_default();
		Ok(ToolOut { is_error: r.get("isError").and_then(Value::as_bool).unwrap_or(false), text, structured: r.get("structuredContent").cloned() })
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn sse_picks_the_reply_by_id() {
		let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"ok\":true}}\n\n";
		assert_eq!(parse_sse(body, 3).unwrap()["result"]["ok"], json!(true));
		assert!(parse_sse(body, 4).is_none());
	}
	#[test]
	fn insufficient_scope_from_header_or_body() {
		let body = r#"{"error":"insufficient_scope","error_description":"This operation needs the billing:read scope"}"#;
		assert_eq!(insufficient_scope(None, body), Some(vec![]));
		assert_eq!(insufficient_scope(Some(r#"Bearer error="insufficient_scope", scope="billing:read""#), "x"), Some(vec!["billing:read".to_string()]));
		// the live header lists every scope the call needs, held ones too
		assert_eq!(insufficient_scope(Some(r#"Bearer error="insufficient_scope", scope="user:read billing:read""#), body).map(|v| v.len()), Some(2));
		assert_eq!(insufficient_scope(None, r#"{"error":"forbidden"}"#), None);
		assert_eq!(insufficient_scope(Some(r#"Bearer error="invalid_token""#), "nope"), None);
	}
	#[test]
	fn sse_joins_multiline_data() {
		let body = "data: {\"jsonrpc\":\"2.0\",\r\ndata: \"id\":1,\"result\":1}\r\n\r\n";
		assert_eq!(parse_sse(body, 1).unwrap()["result"], json!(1));
	}
}
