//! A lens is data: what one server hides inside its tools, as constant programs and patterns.
//! Only this module renders program text. Arguments enter a program as one JSON literal.

use crate::auth::Scope;
use crate::mcp::ToolOut;
use crate::runner::Observation;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub const ARGS_SLOT: &str = "__ARGS__";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lens {
	pub name: String,
	/// The lens applies when the server URL starts with this.
	pub server_match: String,
	pub catalog: Option<CatalogSpec>,
	pub invoke: Option<ProgramTemplate>,
	#[serde(default)]
	pub scope_map: ScopeMapSpec,
	#[serde(default)]
	pub escalating: BTreeSet<Scope>,
	#[serde(default)]
	pub refusals: Vec<RefusalPattern>,
	/// Facts about the lens and when they were checked; shown by `clfl tools`.
	#[serde(default)]
	pub notes: Vec<String>,
	/// Reads that fill a parameter the words left open (open.md #9): a record id from its name, the
	/// one account. Data, so the core names no operation.
	#[serde(default)]
	pub lookups: Vec<Lookup>,
}

/// How one parameter is found by a read instead of a question. The read runs only to resolve; a
/// read that finds none or several asks, with what it found as the choices.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Lookup {
	/// The parameter it fills (`dns_record_id`).
	pub key: String,
	/// The read, by operation name (`GET /zones/{zone_id}/dns_records`). Its own required
	/// parameters come from the arguments already filled.
	pub read: String,
	/// The row field that is the value (`id`).
	pub value: String,
	/// Row fields the user's words may name a row by (`name`, `type`).
	#[serde(default)]
	pub by: Vec<String>,
	/// Row fields a question shows for each choice.
	#[serde(default)]
	pub show: Vec<String>,
	/// True: only the words pick a row. False: a read that finds exactly one row fills it with no
	/// words (the one account a login sees).
	#[serde(default)]
	pub named: bool,
	/// A read operation missing this key, with no row named, runs once per row instead (every zone),
	/// with `each_value` as the key (the zone id: no name lookup per call) and the row's first `by`
	/// field as the label on its rows.
	#[serde(default)]
	pub each: bool,
	#[serde(default)]
	pub each_value: Option<String>,
	/// Constant query arguments for the read, where the read declares them (`per_page`).
	#[serde(default)]
	pub query: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogSpec {
	/// The tool to call, and the name of its program argument.
	pub tool: String,
	pub arg: String,
	/// Constant program text that returns `[{method, path, summary, group}]`, or entries in the
	/// compact form `[method, path, summary]`.
	pub program: String,
	/// Constant extra arguments for the call. Cloudflare's search caps a reply at about 6000
	/// tokens unless `truncate: false`.
	#[serde(default)]
	pub args: serde_json::Map<String, serde_json::Value>,
	/// Seconds a fetched catalog is reused before it is read again.
	#[serde(default = "default_ttl")]
	pub ttl: u64,
}
fn default_ttl() -> u64 {
	3600
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgramTemplate {
	pub id: String,
	pub tool: String,
	pub arg: String,
	/// Constant text with one `__ARGS__` slot.
	pub text: String,
}

/// How a catalog's permission group maps to an OAuth scope.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(tag = "rule", rename_all = "snake_case")]
pub enum ScopeMapSpec {
	/// No known rule: the plan's need is unknown until a refusal names it (open question 1).
	#[default]
	None,
	/// The group name is the scope.
	Same,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefusalPattern {
	/// Substring of the tool's text output.
	#[serde(default)]
	pub contains: Option<String>,
	/// Regex over the text; its first group is captured.
	#[serde(default)]
	pub regex: Option<String>,
	/// Field of structuredContent whose string value is captured.
	#[serde(default)]
	pub field: Option<String>,
	/// missing_scope, no_oauth_scope, invalid_field, unknown_path, or known_names: the server
	/// listed the names it does know (its first group, comma separated), of `kind`.
	pub observe: String,
	/// The kind of name a known_names refusal lists (`zone`), as `resolve::Seen` keys it.
	#[serde(default)]
	pub kind: Option<String>,
}

const BUILTIN: &[&str] = &[include_str!("../lenses/cloudflare.json")];

/// The lens for `server`: a user lens in `<config>/lenses/*.json` first, then the built-in ones.
pub fn find(server: &str, config: &std::path::Path) -> Option<Lens> {
	let mut all: Vec<Lens> = std::fs::read_dir(config.join("lenses"))
		.map(|d| d.flatten().filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()).collect())
		.unwrap_or_default();
	all.extend(BUILTIN.iter().map(|t| serde_json::from_str::<Lens>(t).expect("built-in lens parses")));
	all.into_iter().find(|l| server.starts_with(&l.server_match))
}

/// Serialise `args` as a JS-safe literal: JSON, with U+2028 and U+2029 escaped (legal in JSON
/// strings, line terminators in older JS).
pub fn js_literal(args: &Value) -> String {
	serde_json::to_string(args).expect("json").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

pub fn render(t: &ProgramTemplate, args: &Value) -> String {
	t.text.replacen(ARGS_SLOT, &js_literal(args), 1)
}

fn missing_scope_in_text(text: &str) -> Option<String> {
	let re = Regex::new(r#"missingScope["']?\s*[:=]\s*["']?([\w.:\-]+)"#).expect("regex");
	re.captures(text).map(|c| c[1].to_string())
}

/// Read a tool result into an Observation. Generic MCP refusal fields first, then the lens.
pub fn read_refusal(l: Option<&Lens>, raw: &ToolOut, step: usize) -> Observation {
	let field = |k: &str| raw.structured.as_ref().and_then(|s| s.get(k)).and_then(Value::as_str).map(String::from);
	if let Some(l) = l {
		for p in &l.refusals {
			let hit = if let Some(c) = &p.contains {
				raw.text.contains(c.as_str()).then(String::new)
			} else if let Some(r) = &p.regex {
				Regex::new(r).ok().and_then(|re| re.captures(&raw.text).map(|c| c.get(1).map(|m| m.as_str().to_string()).unwrap_or_default()))
			} else if let Some(f) = &p.field {
				field(f)
			} else {
				None
			};
			if let Some(v) = hit {
				match p.observe.as_str() {
					"missing_scope" if !v.is_empty() => return Observation::MissingScope { step, scope: v, group: None },
					"no_oauth_scope" => return Observation::NoOauthScope { step },
					"unknown_path" => return Observation::UnknownPath { step },
					"invalid_field" => return Observation::InvalidField { step, field: v, msg: raw.text.chars().take(300).collect() },
					"known_names" if raw.is_error && !v.is_empty() => {
						if let Some(kind) = &p.kind {
							let names = v.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
							return Observation::KnownNames { step, kind: kind.clone(), names, raw: raw.text.chars().take(500).collect() };
						}
					}
					_ => {}
				}
			}
		}
	}
	if !raw.is_error {
		let value = raw
			.structured
			.as_ref()
			.map(|s| s.get("result").cloned().unwrap_or_else(|| s.clone()))
			.or_else(|| serde_json::from_str(&raw.text).ok())
			.unwrap_or_else(|| Value::String(raw.text.clone()));
		return Observation::Ok { step, value };
	}
	if let Some(s) = field("missingScope").or_else(|| missing_scope_in_text(&raw.text)) {
		return Observation::MissingScope { step, scope: s, group: None };
	}
	if let Some(s) = raw.structured.as_ref() {
		let unknown: Vec<String> = s.get("unknown").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
		if let Some(f) = unknown.first() {
			return Observation::InvalidField { step, field: f.clone(), msg: raw.text.chars().take(300).collect() };
		}
	}
	Observation::Other { step, raw: raw.text.chars().take(500).collect() }
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn builtin_lens_parses_and_matches_by_url() {
		let l = find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/nonexistent")).unwrap();
		assert_eq!(l.name, "cloudflare");
		assert!(l.escalating.contains("account-api-tokens.write"));
		assert!(find("http://127.0.0.1:9/mcp", std::path::Path::new("/nonexistent")).is_none());
	}

	#[test]
	fn arguments_enter_as_one_literal() {
		let t = ProgramTemplate { id: "x".into(), tool: "execute".into(), arg: "code".into(), text: "async () => { const a = __ARGS__; return a; }".into() };
		let evil = json!({"path": "/zones\"); fetch(\"x", "s": "a\u{2028}b", "n": "__ARGS__"});
		let out = render(&t, &evil);
		assert!(out.contains("\\u2028"));
		assert!(!out.contains('\u{2028}'));
		// the literal round-trips: nothing in it escaped the JSON string context
		let lit = out.strip_prefix("async () => { const a = ").unwrap().strip_suffix("; return a; }").unwrap();
		assert_eq!(serde_json::from_str::<Value>(lit).unwrap(), evil);
	}

	#[test]
	fn refusal_fields_and_text() {
		let r = ToolOut { is_error: true, text: "Forbidden. missingScope: dns.write".into(), structured: None };
		assert!(matches!(read_refusal(None, &r, 0), Observation::MissingScope { scope, .. } if scope == "dns.write"));
		let r = ToolOut { is_error: true, text: "x".into(), structured: Some(json!({"missingScope": "zone.read"})) };
		assert!(matches!(read_refusal(None, &r, 0), Observation::MissingScope { scope, .. } if scope == "zone.read"));
		let l = find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/nonexistent")).unwrap();
		let r = ToolOut { is_error: true, text: "No OAuth scope covers this endpoint".into(), structured: None };
		assert!(matches!(read_refusal(Some(&l), &r, 2), Observation::NoOauthScope { step: 2 }));
		let r = ToolOut { is_error: false, text: "[1]".into(), structured: None };
		assert!(matches!(read_refusal(None, &r, 0), Observation::Ok { value, .. } if value == json!([1])));
	}
}
