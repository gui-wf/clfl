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

/// About 2000 tokens: what a read reply's rows may take before columns, then rows, are left out.
/// A small local model's whole window can be 4096 tokens; 20 zones in full are about 7000.
pub const ROWS_BUDGET: usize = 6000;

fn blank(x: &Value) -> bool {
	match x {
		Value::Null => true,
		Value::String(s) => s.is_empty(),
		Value::Array(a) => a.is_empty(),
		Value::Object(o) => o.is_empty(),
		_ => false,
	}
}

fn size(rows: &[Value]) -> usize {
	rows.iter().map(|r| r.to_string().len() + 1).sum()
}

/// A read result shaped for its reader: the rows keep their fields that are plain values (no
/// nested objects or lists, no nulls or empty strings), in the server's order, and if that is
/// still over `budget` bytes the last columns, then the last rows, are left out. The envelope
/// keeps its shape (`.result[]` stays `.result[]`). Returns the note that says what was left out
/// and how to get it (`full`), or None when nothing was.
pub fn compact(v: &Value, budget: usize) -> (Value, Option<String>) {
	let (mut out, key) = match v {
		Value::Array(_) => (v.clone(), None),
		Value::Object(o) => match o.iter().find(|(_, x)| x.as_array().is_some_and(|a| a.iter().any(Value::is_object))) {
			Some((k, _)) => (Value::Object(o.iter().filter(|(_, x)| !blank(x)).map(|(k, x)| (k.clone(), x.clone())).collect()), Some(k.clone())),
			None => return (v.clone(), None),
		},
		_ => return (v.clone(), None),
	};
	let arr = match &key {
		None => out.as_array_mut(),
		Some(k) => out.get_mut(k).and_then(Value::as_array_mut),
	}
	.expect("rows");
	let n = arr.len();
	let mut dropped: Vec<String> = Vec::new();
	let mut cols: Vec<String> = Vec::new();
	for r in arr.iter_mut() {
		if let Value::Object(o) = r {
			for (k, x) in o.iter() {
				if x.is_object() || x.is_array() {
					if !blank(x) && !dropped.contains(k) {
						dropped.push(k.clone());
					}
				} else if !blank(x) && !cols.contains(k) {
					cols.push(k.clone());
				}
			}
			o.retain(|_, x| !x.is_object() && !x.is_array() && !blank(x));
		}
	}
	// name and id go last: they are what a follow-up names
	while size(arr) > budget && cols.len() > 2 {
		let at = cols.iter().rposition(|c| c != "name" && c != "id").unwrap_or(cols.len() - 1);
		let c = cols.remove(at);
		for r in arr.iter_mut() {
			if let Value::Object(o) = r {
				o.remove(&c);
			}
		}
		dropped.push(c);
	}
	let mut kept = n;
	while kept > 1 && size(&arr[..kept]) > budget {
		kept -= 1;
	}
	arr.truncate(kept);
	if dropped.is_empty() && kept == n {
		return (v.clone(), None);
	}
	let mut parts = Vec::new();
	if kept < n {
		parts.push(format!("showing {kept} of {n} rows"));
	}
	if !dropped.is_empty() {
		parts.push(format!("fields left out: {}", dropped.join(", ")));
	}
	(out, Some(format!("{}; add the word full for everything", parts.join("; "))))
}

/// A read result for a person: rows of objects as a table, anything else as indented JSON.
pub fn table(v: &Value) -> String {
	let rows = crate::resolve::rows(v);
	if rows.is_empty() {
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
	let mut out = cols.iter().zip(&w).map(|(c, w)| format!("{:w$}", c.to_uppercase())).collect::<Vec<_>>().join("  ").trim_end().to_string();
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
		assert_eq!(table(&json!({"result": [{"name": "abicoca.pt"}], "success": true})), "NAME\nabicoca.pt");
	}
	#[test]
	fn compact_keeps_plain_fields_then_names() {
		let z = |i: usize| json!({"id": format!("id{i}"), "name": format!("zone{i}.pt"), "status": "active", "paused": false, "owner": {"id": null}, "permissions": ["#zone:read"], "plan": {"name": "Free"}, "tenant": null});
		let v = json!({"result": (0..3).map(z).collect::<Vec<_>>(), "success": true, "errors": []});
		let (c, note) = compact(&v, 10_000);
		assert_eq!(c["result"][0], json!({"id": "id0", "name": "zone0.pt", "status": "active", "paused": false}));
		assert_eq!(c.get("errors"), None);
		assert_eq!(note.unwrap(), "fields left out: owner, permissions, plan; add the word full for everything");
		let (c, note) = compact(&v, 100);
		assert_eq!(c["result"][2], json!({"id": "id2", "name": "zone2.pt"}));
		assert!(note.unwrap().starts_with("fields left out: owner, permissions, plan, paused, status"));
		let (c, note) = compact(&v, 40);
		assert_eq!(c["result"].as_array().unwrap().len(), 1);
		assert!(note.unwrap().starts_with("showing 1 of 3 rows"));
		let flat = json!([{"name": "a", "ttl": 1}]);
		assert_eq!(compact(&flat, 10_000), (flat.clone(), None));
	}
}
