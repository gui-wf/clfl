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
	/// Bodies an operation's words build (open.md: "say what you want"): a template, and the part
	/// of it picked from a read's rows by the words the reading left over. Data, so the core names
	/// no operation and no field.
	#[serde(default)]
	pub shapes: Vec<Shape>,
}

/// The body of one write op, from a template. `{said}`, `{name}` and `{<arg>}` (any string argument
/// of the step) are put in keys and strings; the string `{picked}` marks where the picked rows go.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Shape {
	/// The operation, by name (`POST /accounts/{account_id}/tokens`).
	pub op: String,
	/// The step argument the template fills (`body`).
	#[serde(default = "default_into")]
	pub into: String,
	/// Template of the default `name`, when the words gave none.
	#[serde(default)]
	pub name: Option<String>,
	pub template: Value,
	#[serde(default)]
	pub pick: Option<Pick>,
	/// A field of the result the server shows once and never again (a token's secret).
	#[serde(default)]
	pub shown_once: Option<String>,
}
fn default_into() -> String {
	"body".into()
}

/// Rows of a read, named by the words: those whose `by` field's words are all among them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pick {
	/// The read, by operation name; its required parameters come from the step's arguments.
	pub read: String,
	/// The row field the words name a row by (`name`).
	pub by: String,
	/// Each picked row enters the body as `{<as>: row[<value>]}`.
	pub value: String,
	#[serde(rename = "as")]
	pub as_key: String,
	/// Only rows whose field equals, or whose array field holds, this value.
	#[serde(default, rename = "where")]
	pub where_: serde_json::Map<String, Value>,
	/// Words that mean the same in this server's names; each set reads as its first word
	/// (the dashboard says Edit where the API says Write).
	#[serde(default)]
	pub same: Vec<Vec<String>>,
	/// The plural the plan and questions call the rows (`permission groups`).
	#[serde(default)]
	pub kind: Option<String>,
	/// The short label a person reads the pick under (`perms`).
	#[serde(default)]
	pub label: Option<String>,
}

/// What a pick found among the rows.
#[derive(Debug, Clone, PartialEq)]
pub enum Picked {
	/// The one row the words name.
	One(usize),
	/// Several rows the words name equally well.
	Several(Vec<usize>),
	/// None: the rows nearest to the words, best first.
	None(Vec<usize>),
}

impl Pick {
	fn word(&self, w: &str) -> String {
		let w = w.to_lowercase();
		let w = self.same.iter().find(|set| set.iter().any(|x| x.eq_ignore_ascii_case(&w))).and_then(|set| set.first()).map(|f| f.to_lowercase()).unwrap_or(w);
		if w.len() > 3 { w.strip_suffix('s').map(String::from).unwrap_or(w) } else { w }
	}
	fn words(&self, s: &str) -> Vec<String> {
		crate::repertoire::tokens(s).iter().map(|t| self.word(t)).collect()
	}
	pub fn admits(&self, r: &serde_json::Map<String, Value>) -> bool {
		self.where_.iter().all(|(k, want)| match r.get(k) {
			Some(Value::Array(a)) => a.contains(want),
			Some(v) => v == want,
			// a row that does not carry the field is not filtered by it
			None => true,
		})
	}
	/// How many of a row's `by` words are among the said words.
	pub fn overlap(&self, r: &serde_json::Map<String, Value>, said: &[String]) -> usize {
		let set: BTreeSet<String> = said.iter().flat_map(|w| self.words(w)).collect();
		r.get(&self.by).and_then(Value::as_str).map(|n| self.words(n).iter().filter(|t| set.contains(*t)).count()).unwrap_or(0)
	}
	/// The rows the words name: every row whose `by` words are all among the words; of those, the
	/// ones no other covers more of (`Pages Write` gives way to `Cloudflare Pages Write` when both
	/// are said). Exactly one is a pick; several are a question.
	pub fn pick(&self, rows: &[serde_json::Map<String, Value>], said: &[String]) -> Picked {
		let words: Vec<String> = said.iter().flat_map(|w| self.words(w)).collect();
		let set: BTreeSet<&String> = words.iter().collect();
		let named: Vec<(usize, Vec<String>)> =
			rows.iter().enumerate().filter(|(_, r)| self.admits(r)).filter_map(|(i, r)| Some((i, self.words(r.get(&self.by)?.as_str()?)))).filter(|(_, n)| !n.is_empty()).collect();
		let covered: Vec<&(usize, Vec<String>)> = named.iter().filter(|(_, n)| n.iter().all(|t| set.contains(t))).collect();
		let wider = |a: &Vec<String>, b: &Vec<String>| a.len() < b.len() && a.iter().all(|t| b.contains(t));
		let top: Vec<&(usize, Vec<String>)> = covered.iter().filter(|(_, n)| !covered.iter().any(|(_, m)| wider(n, m))).copied().collect();
		match top.len() {
			1 => Picked::One(top[0].0),
			0 => {
				let mut near: Vec<(usize, usize)> = named.iter().map(|(i, n)| (n.iter().filter(|t| set.contains(t)).count(), *i)).filter(|(c, _)| *c > 0).collect();
				near.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
				Picked::None(near.into_iter().map(|(_, i)| i).collect())
			}
			_ => Picked::Several(top.iter().map(|(i, _)| *i).collect()),
		}
	}
}

/// The template with its slots filled, and the JSON pointer (below the template) of `{picked}`.
pub fn instantiate(t: &Value, vars: &std::collections::BTreeMap<String, String>) -> (Value, Option<String>) {
	fn fill(s: &str, vars: &std::collections::BTreeMap<String, String>) -> String {
		vars.iter().fold(s.to_string(), |acc, (k, v)| acc.replace(&format!("{{{k}}}"), v))
	}
	fn go(v: &Value, at: &str, vars: &std::collections::BTreeMap<String, String>, hole: &mut Option<String>) -> Value {
		match v {
			Value::String(s) if s == "{picked}" => {
				*hole = Some(at.to_string());
				Value::Array(vec![])
			}
			Value::String(s) => Value::String(fill(s, vars)),
			Value::Array(a) => Value::Array(a.iter().enumerate().map(|(i, x)| go(x, &format!("{at}/{i}"), vars, hole)).collect()),
			Value::Object(o) => Value::Object(
				o.iter()
					.map(|(k, x)| {
						let k = fill(k, vars);
						let x = go(x, &format!("{at}/{}", k.replace('~', "~0").replace('/', "~1")), vars, hole);
						(k, x)
					})
					.collect(),
			),
			x => x.clone(),
		}
	}
	let mut hole = None;
	let v = go(t, "", vars, &mut hole);
	(v, hole)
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
	/// Constant extra arguments of the call (`truncate: false`: Cloudflare's execute otherwise keeps
	/// the first items of a long array that fit about 6000 tokens and drops the rest).
	#[serde(default)]
	pub args: serde_json::Map<String, Value>,
}

/// The marker a server left where it cut a reply short (`--- TRUNCATED --- 312 more items`).
pub fn truncation(v: &Value) -> Option<String> {
	match v {
		Value::String(s) if s.contains("--- TRUNCATED ---") => Some(s.trim().to_string()),
		Value::Array(a) => a.iter().find_map(truncation),
		Value::Object(o) => o.iter().find_map(|(k, x)| if k.contains("TRUNCATED") { Some(k.clone()) } else { truncation(x) }),
		_ => None,
	}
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

	fn groups() -> Vec<serde_json::Map<String, Value>> {
		[
			("p-w", "Pages Write", "com.cloudflare.api.account"),
			("p-r", "Pages Read", "com.cloudflare.api.account"),
			("t-w", "API Tokens Write", "com.cloudflare.api.account"),
			("a-s", "Account Settings Write", "com.cloudflare.api.account"),
			("d-w", "DNS Write", "com.cloudflare.api.account.zone"),
			("w-e", "Workers Scripts Write", "com.cloudflare.api.account"),
			("w-r", "Workers Routes Write", "com.cloudflare.api.account.zone"),
		]
		.iter()
		.map(|(id, n, sc)| json!({"id": id, "name": n, "scopes": [sc]}).as_object().unwrap().clone())
		.collect()
	}

	fn tokens_pick() -> Pick {
		find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/nonexistent")).unwrap().shapes[0].pick.clone().unwrap()
	}

	fn said(s: &str) -> Vec<String> {
		s.split_whitespace().map(String::from).collect()
	}

	#[test]
	fn a_pick_names_the_row_the_words_name() {
		let p = tokens_pick();
		let g = groups();
		let id = |x: Picked| match x {
			Picked::One(i) => g[i].get("id").unwrap().as_str().unwrap().to_string(),
			o => format!("{o:?}"),
		};
		// the words the reading left over in the user's own command; Edit is the dashboard's Write
		assert_eq!(id(p.pick(&g, &said("Cloudflare API Account, Cloudflare Pages, Edit permission"))), "p-w");
		assert_eq!(id(p.pick(&g, &said("pages write"))), "p-w");
		assert_eq!(id(p.pick(&g, &said("pages read"))), "p-r");
		// a zone-scoped group is not an account one, whatever the words
		assert!(matches!(p.pick(&g, &said("dns edit")), Picked::None(_)));
		// the token-minting group needs its own words; "API" alone does not name it
		assert_ne!(id(p.pick(&g, &said("api pages edit"))), "t-w");
		// two groups said equally: a question
		assert!(matches!(p.pick(&g, &said("workers scripts pages edit")), Picked::Several(v) if v.len() == 2));
		// nothing named: the nearest come back, best first
		match p.pick(&g, &said("pages")) {
			Picked::None(near) => assert_eq!(g[near[0]].get("name").unwrap(), "Pages Write"),
			o => panic!("{o:?}"),
		}
	}

	#[test]
	fn a_cut_reply_is_seen_and_unselectable_groups_are_not_picked() {
		let v = json!({"result": [{"id": "a", "name": "A Write"}, "--- TRUNCATED --- 312 more items"]});
		assert_eq!(truncation(&v).as_deref(), Some("--- TRUNCATED --- 312 more items"));
		assert_eq!(truncation(&json!({"result": [{"id": "a"}]})), None);
		let p = tokens_pick();
		let mut g = groups();
		g[0].insert("is_selectable".into(), json!(false));
		assert!(!matches!(p.pick(&g, &said("pages write")), Picked::One(0)));
		assert!(tokens_pick().label.is_some());
		let l = find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/nonexistent")).unwrap();
		assert_eq!(l.invoke.unwrap().args.get("truncate"), Some(&json!(false)));
	}

	#[test]
	fn a_template_fills_keys_and_marks_the_pick() {
		let l = find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/nonexistent")).unwrap();
		let sh = &l.shapes[0];
		let vars = std::collections::BTreeMap::from([("account_id".to_string(), "acc1".to_string()), ("name".to_string(), "n".to_string())]);
		let (v, hole) = instantiate(&sh.template, &vars);
		assert_eq!(v["name"], "n");
		assert_eq!(v["policies"][0]["resources"]["com.cloudflare.api.account.acc1"], "*");
		assert_eq!(hole.as_deref(), Some("/policies/0/permission_groups"));
		assert_eq!(v.pointer(hole.as_deref().unwrap()), Some(&json!([])));
	}

	#[test]
	fn builtin_lens_parses_and_matches_by_url() {
		let l = find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/nonexistent")).unwrap();
		assert_eq!(l.name, "cloudflare");
		assert!(l.escalating.contains("account-api-tokens.write"));
		assert!(find("http://127.0.0.1:9/mcp", std::path::Path::new("/nonexistent")).is_none());
	}

	#[test]
	fn arguments_enter_as_one_literal() {
		let t = ProgramTemplate { id: "x".into(), tool: "execute".into(), arg: "code".into(), text: "async () => { const a = __ARGS__; return a; }".into(), args: Default::default() };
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
