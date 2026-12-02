//! Exit codes and the one error type. Every error carries the command that moves forward.

use serde_json::{Map, Value, json};

/// Exit codes, as the agent contract in design.md 1.3 states them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
	Done = 0,
	Usage = 2,
	NeedsConsent = 3,
	Refused = 4,
	Network = 5,
	Question = 10,
	Proposed = 11,
}

#[derive(Debug)]
pub struct ClflError {
	pub code: Code,
	/// Stable machine code, such as `not_logged_in` or `stale_plan`.
	pub kind: &'static str,
	pub message: String,
	pub next: Option<String>,
	pub extra: Map<String, Value>,
}

impl ClflError {
	pub fn new(code: Code, kind: &'static str, message: impl Into<String>) -> Self {
		ClflError { code, kind, message: message.into(), next: None, extra: Map::new() }
	}
	pub fn next(mut self, n: impl Into<String>) -> Self {
		self.next = Some(n.into());
		self
	}
	pub fn with(mut self, k: &str, v: Value) -> Self {
		self.extra.insert(k.into(), v);
		self
	}
	pub fn usage(msg: impl Into<String>) -> Self {
		Self::new(Code::Usage, "usage", msg)
	}
	pub fn network(msg: impl Into<String>) -> Self {
		Self::new(Code::Network, "network", msg).next("check the connection, then say it again")
	}
	pub fn io(e: std::io::Error, what: &str) -> Self {
		Self::new(Code::Usage, "io", format!("{what}: {e}"))
	}
	pub fn json(&self) -> Value {
		let mut o = Map::new();
		o.insert("kind".into(), json!("error"));
		o.insert("code".into(), json!(self.kind));
		o.insert("message".into(), json!(self.message));
		if let Some(n) = &self.next {
			o.insert("next".into(), json!(n));
		}
		for (k, v) in &self.extra {
			o.insert(k.clone(), v.clone());
		}
		Value::Object(o)
	}
	pub fn human(&self) -> String {
		match &self.next {
			Some(n) => format!("{}\nnext: {n}", self.message),
			None => self.message.clone(),
		}
	}
}

impl From<reqwest::Error> for ClflError {
	fn from(e: reqwest::Error) -> Self {
		// reqwest errors never contain headers, so no token can leak through Display
		ClflError::network(format!("network: {e}"))
	}
}
