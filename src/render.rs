//! Terminal and JSON output. On a pipe every reply is one JSON document; on a terminal, lines a
//! person reads. Never a token: replies are built from plans, grants and server data only.

use crate::error::Code;
use serde_json::{Map, Value};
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

/// About 1000 tokens: what a read reply's rows may take before columns, then rows, are left out.
/// Measured with granite-4.2-3b in 4096 positions (harn-granite T2): 20 zones in full are about
/// 7000 tokens; at 6000 bytes the prompt overflowed the window, at 3000 all 20 were named.
pub const ROWS_BUDGET: usize = 3000;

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
	// a column with one value in every row goes first (it tells rows apart by nothing), then
	// from the right; name and id go last: they are what a follow-up names
	while size(arr) > budget && cols.len() > 2 {
		let same = |c: &String| n > 1 && arr.iter().map(|r| r.get(c).map(Value::to_string)).collect::<std::collections::BTreeSet<_>>().len() == 1;
		let keep = |c: &String| c == "name" || c == "id";
		let at = cols.iter().position(|c| !keep(c) && same(c)).or_else(|| cols.iter().rposition(|c| !keep(c))).unwrap_or(cols.len() - 1);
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

/// Rows narrowed to those holding one of `words` as a whole field value ("dns records
/// skyisnt.blue lifeq-demo.skyisnt.blue": the second word picks the record). A word no row holds
/// narrows nothing. The envelope keeps its shape.
pub fn narrow(v: &Value, words: &[String]) -> (Value, Option<String>) {
	let hit = |r: &Value, w: &str| r.as_object().is_some_and(|o| o.values().any(|x| x.as_str().is_some_and(|s| s.eq_ignore_ascii_case(w))));
	let mut out = v.clone();
	let arr = match &mut out {
		Value::Array(a) => a,
		Value::Object(o) => match o.values_mut().find(|x| x.as_array().is_some_and(|a| a.iter().any(Value::is_object))) {
			Some(Value::Array(a)) => a,
			_ => return (out, None),
		},
		_ => return (out, None),
	};
	let used: Vec<&String> = words.iter().filter(|w| arr.iter().any(|r| hit(r, w))).collect();
	if used.is_empty() {
		return (out, None);
	}
	let n = arr.len();
	arr.retain(|r| used.iter().any(|w| hit(r, w)));
	let note = format!("{} of {n} rows: those holding {}", arr.len(), used.iter().map(|w| w.as_str()).collect::<Vec<_>>().join(", "));
	(out, Some(note))
}

/// Rows narrowed by loose words ("mx", "lifeq-demo"): a word narrows when some row holds it as a
/// whole field value or as the first label of one (lifeq-demo of lifeq-demo.skyisnt.blue). Words
/// that hit the same field are alternatives; words that hit different fields all apply. A word no
/// row holds narrows nothing and comes back unused.
pub fn narrow_rows(rows: Vec<Map<String, Value>>, words: &[String]) -> (Vec<Map<String, Value>>, Vec<String>, Vec<String>) {
	let hits = |r: &Map<String, Value>, w: &str| -> Vec<String> {
		let w = w.to_lowercase();
		r.iter().filter(|(_, x)| x.as_str().is_some_and(|s| { let s = s.to_lowercase(); s == w || s.starts_with(&format!("{w}.")) })).map(|(k, _)| k.clone()).collect()
	};
	let mut groups: Vec<(String, Vec<String>)> = Vec::new();
	let (mut used, mut unused) = (Vec::new(), Vec::new());
	for w in words {
		let mut fields: Vec<String> = rows.iter().flat_map(|r| hits(r, w)).collect();
		fields.sort();
		match fields.first() {
			Some(f) => {
				match groups.iter_mut().find(|g| &g.0 == f) {
					Some(g) => g.1.push(w.clone()),
					None => groups.push((f.clone(), vec![w.clone()])),
				}
				used.push(w.clone());
			}
			None => unused.push(w.clone()),
		}
	}
	let kept = rows.into_iter().filter(|r| groups.iter().all(|(_, ws)| ws.iter().any(|w| !hits(r, w).is_empty()))).collect();
	(kept, used, unused)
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
	read_line().unwrap_or_default().trim().to_lowercase()
}

/// Every terminal line clfl reads comes through one reader, so a wait that ends (the browser
/// answered before a paste) leaves the next line to the next question instead of eating it.
fn lines() -> &'static std::sync::Mutex<std::sync::mpsc::Receiver<String>> {
	static L: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Receiver<String>>> = std::sync::OnceLock::new();
	L.get_or_init(|| {
		let (tx, rx) = std::sync::mpsc::channel();
		std::thread::spawn(move || {
			let mut line = String::new();
			while std::io::stdin().read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
				if tx.send(std::mem::take(&mut line)).is_err() {
					break;
				}
			}
		});
		std::sync::Mutex::new(rx)
	})
}

/// The next terminal line, waiting for it; None at the end of input.
pub fn read_line() -> Option<String> {
	lines().lock().ok()?.recv().ok()
}

/// A terminal line already typed, without waiting.
pub fn try_line() -> Option<String> {
	lines().lock().ok()?.try_recv().ok()
}

pub fn is_yes(a: &str) -> bool {
	matches!(a, "y" | "yes" | "s" | "sim")
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn loose_words_narrow_rows_by_field() {
		let rows: Vec<Map<String, Value>> = [("a.pt", "abicoca.pt", "MX"), ("a.pt", "www.abicoca.pt", "CNAME"), ("s.blue", "lifeq-demo.skyisnt.blue", "CNAME"), ("s.blue", "skyisnt.blue", "MX")]
			.iter()
			.map(|(z, n, t)| serde_json::json!({"zone": z, "name": n, "type": t}).as_object().unwrap().clone())
			.collect();
		let w = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
		let (k, used, unused) = narrow_rows(rows.clone(), &w("mx email"));
		assert_eq!((k.len(), used, unused), (2, w("mx"), w("email")));
		assert_eq!(narrow_rows(rows.clone(), &w("lifeq-demo")).0.len(), 1);
		assert_eq!(narrow_rows(rows.clone(), &w("lifeq-demo mx")).0.len(), 0);
		assert_eq!(narrow_rows(rows.clone(), &w("mx cname")).0.len(), 4);
	}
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
		assert!(note.unwrap().starts_with("fields left out: owner, permissions, plan, status, paused"));
		let (c, note) = compact(&v, 40);
		assert_eq!(c["result"].as_array().unwrap().len(), 1);
		assert!(note.unwrap().starts_with("showing 1 of 3 rows"));
		let recs = json!({"result": [{"id": "1", "name": "a.x", "content": "c1", "ttl": 1}, {"id": "2", "name": "b.x", "content": "c2", "ttl": 1}]});
		let (c, _) = compact(&recs, 80);
		assert_eq!(c["result"][0], json!({"id": "1", "name": "a.x", "content": "c1"}));
		let (c, note) = narrow(&recs, &["B.x".into(), "nothing".into()]);
		assert_eq!(c["result"], json!([{"id": "2", "name": "b.x", "content": "c2", "ttl": 1}]));
		assert_eq!(note.unwrap(), "1 of 2 rows: those holding B.x");
		let flat = json!([{"name": "a", "ttl": 1}]);
		assert_eq!(compact(&flat, 10_000), (flat.clone(), None));
	}
}
