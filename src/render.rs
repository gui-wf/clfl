//! Terminal and JSON output. On a pipe every reply is one JSON document; on a terminal, lines a
//! person reads. Never a token: replies are built from plans, grants and server data only.

use crate::error::Code;
use serde_json::Value;
use std::io::{IsTerminal, Write};

pub struct Reply {
	pub code: Code,
	pub json: Value,
	pub human: String,
}

impl Reply {
	pub fn new(code: Code, json: Value, human: impl Into<String>) -> Reply {
		Reply { code, json, human: human.into() }
	}
}

pub fn stdout_tty() -> bool {
	std::io::stdout().is_terminal()
}
pub fn stdin_tty() -> bool {
	std::io::stdin().is_terminal()
}

/// JSON on one line with a space after `:` and `,`, as people write it.
pub fn pyjson(v: &Value) -> String {
	match v {
		Value::Array(a) => format!("[{}]", a.iter().map(pyjson).collect::<Vec<_>>().join(", ")),
		Value::Object(o) => format!("{{{}}}", o.iter().map(|(k, v)| format!("{}: {}", Value::String(k.clone()), pyjson(v))).collect::<Vec<_>>().join(", ")),
		x => x.to_string(),
	}
}

/// A read result for a person: rows of objects as a table, anything else as indented JSON.
pub fn table(v: &Value) -> String {
	let rows = crate::resolve::rows(v);
	if rows.is_empty() || !v.is_array() {
		return serde_json::to_string_pretty(v).unwrap_or_default();
	}
	let mut cols: Vec<String> = Vec::new();
	for r in &rows {
		for (k, x) in r {
			if !cols.contains(k) && !x.is_object() && !x.is_array() {
				cols.push(k.clone());
			}
		}
	}
	let cell = |r: &serde_json::Map<String, Value>, c: &str| match r.get(c) {
		Some(Value::String(s)) => s.clone(),
		Some(Value::Null) | None => String::new(),
		Some(x) => x.to_string(),
	};
	let w: Vec<usize> = cols.iter().map(|c| rows.iter().map(|r| cell(r, c).chars().count()).max().unwrap_or(0).max(c.len())).collect();
	let mut out = cols.iter().zip(&w).map(|(c, w)| format!("{:w$}", c.to_uppercase())).collect::<Vec<_>>().join("  ");
	for r in &rows {
		out.push('\n');
		out.push_str(cols.iter().zip(&w).map(|(c, w)| format!("{:w$}", cell(r, c))).collect::<Vec<_>>().join("  ").trim_end());
	}
	out.trim_end().to_string()
}

/// Print a line a person sees before the network part (only on the human path).
pub fn say(json: bool, line: &str) {
	if !json {
		let mut o = std::io::stdout().lock();
		let _ = writeln!(o, "{line}");
		let _ = o.flush();
	}
}

pub fn emit(r: &Reply, json: bool) {
	let mut o = std::io::stdout().lock();
	if json {
		let _ = writeln!(o, "{}", r.json);
	} else if !r.human.is_empty() {
		let _ = writeln!(o, "{}", r.human);
	}
	let _ = o.flush();
}

/// Ask a question on the terminal; the answer, lowercased and trimmed.
pub fn prompt(q: &str) -> String {
	let mut o = std::io::stdout().lock();
	let _ = write!(o, "{q} ");
	let _ = o.flush();
	drop(o);
	let mut s = String::new();
	let _ = std::io::stdin().read_line(&mut s);
	s.trim().to_lowercase()
}

pub fn is_yes(a: &str) -> bool {
	matches!(a, "y" | "yes" | "s" | "sim")
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	#[test]
	fn pyjson_spacing() {
		assert_eq!(pyjson(&json!({"zone": "skyisnt.blue", "n": [1, 2]})), r#"{"zone": "skyisnt.blue", "n": [1, 2]}"#);
	}
	#[test]
	fn rows_as_table() {
		let t = table(&json!([{"name": "abicoca.pt", "status": "active"}, {"name": "skyisnt.blue", "status": "active"}]));
		assert_eq!(t, "NAME          STATUS\nabicoca.pt    active\nskyisnt.blue  active");
	}
}
