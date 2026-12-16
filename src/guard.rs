//! The Guard is deterministic and the only thing that says yes to a plan: schema, path, scope,
//! escalation and staleness. The runner takes only a `Checked`.

use crate::auth::{Grant, Scope};
use crate::plan::Plan;
use crate::repertoire::{Invocation, OpId, Repertoire};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub struct Checked(Plan);

impl Checked {
	pub fn into_plan(self) -> Plan {
		self.0
	}
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum Problem {
	Schema { step: usize, pointer: String, msg: String },
	Path { msg: String },
	NeedsScope { scopes: BTreeSet<Scope> },
	Escalating { scope: Scope },
	Stale { op: OpId },
}

impl Problem {
	pub fn text(&self) -> String {
		match self {
			Problem::Schema { pointer, msg, .. } => format!("{pointer}: {msg}"),
			Problem::Path { msg } => msg.clone(),
			Problem::NeedsScope { scopes } => format!("needs {}", scopes.iter().cloned().collect::<Vec<_>>().join(" ")),
			Problem::Escalating { scope } => format!("{scope} grants more than itself; it is asked for only in the click of a plan that needs it, or by name at clfl login"),
			Problem::Stale { op } => format!("operation {op} is no longer offered"),
		}
	}
}

/// The schema as handed to a model: every object closed. An object without `properties` gets an
/// empty set and every object gets `additionalProperties: false`, so a constrained decoder can only
/// write declared fields, and `validate` refuses the same undeclared keys.
pub fn close(schema: &Value) -> Value {
	match schema {
		Value::Object(o) => {
			let mut c: serde_json::Map<String, Value> = o.iter().map(|(k, v)| (k.clone(), if k == "properties" { v.clone() } else { close(v) })).collect();
			if let Some(Value::Object(ps)) = o.get("properties") {
				c.insert("properties".into(), Value::Object(ps.iter().map(|(k, v)| (k.clone(), close(v))).collect()));
			}
			let is_obj = o.get("type").is_some_and(|t| t == "object" || t.as_array().is_some_and(|a| a.iter().any(|x| x == "object"))) || o.contains_key("properties");
			if is_obj {
				c.entry("properties").or_insert_with(|| json!({}));
				c.insert("additionalProperties".into(), Value::Bool(false));
			}
			Value::Object(c)
		}
		Value::Array(a) => Value::Array(a.iter().map(close).collect()),
		x => x.clone(),
	}
}

/// JSON pointers of objects in a schema that a model could fill with keys of its own choosing.
#[cfg(test)]
pub fn open_objects(schema: &Value, at: &str, out: &mut Vec<String>) {
	if let Value::Object(o) = schema {
		let is_obj = o.get("type").is_some_and(|t| t == "object" || t.as_array().is_some_and(|a| a.iter().any(|x| x == "object"))) || o.contains_key("properties");
		if is_obj && (o.get("additionalProperties") != Some(&Value::Bool(false)) || !o.contains_key("properties")) {
			out.push(if at.is_empty() { "/".into() } else { at.into() });
		}
		for (k, v) in o {
			if k == "properties" {
				if let Value::Object(ps) = v {
					for (p, s) in ps {
						open_objects(s, &format!("{at}/properties/{p}"), out);
					}
				}
			} else {
				open_objects(v, &format!("{at}/{k}"), out);
			}
		}
	} else if let Value::Array(a) = schema {
		for (i, v) in a.iter().enumerate() {
			open_objects(v, &format!("{at}/{i}"), out);
		}
	}
}

pub fn required(schema: &Value) -> Vec<String> {
	schema.get("required").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Validate `v` against the subset of JSON Schema that tool input schemas use: type, enum,
/// minimum, maximum, required, properties. A property the schema does not declare is refused.
pub fn validate(v: &Value, schema: &Value, pointer: &str, step: usize, out: &mut Vec<Problem>) {
	let p = |msg: String| Problem::Schema { step, pointer: if pointer.is_empty() { "/".into() } else { pointer.into() }, msg };
	if let Some(t) = schema.get("type") {
		let types: Vec<&str> = match t {
			Value::String(s) => vec![s.as_str()],
			Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
			_ => vec![],
		};
		let ok = types.is_empty()
			|| types.iter().any(|t| match *t {
				"string" => v.is_string(),
				"integer" => v.is_i64() || v.is_u64(),
				"number" => v.is_number(),
				"boolean" => v.is_boolean(),
				"object" => v.is_object(),
				"array" => v.is_array(),
				"null" => v.is_null(),
				_ => true,
			});
		if !ok {
			out.push(p(format!("must be {}", types.join(" or "))));
			return;
		}
	}
	if let Some(e) = schema.get("enum").and_then(Value::as_array)
		&& !e.contains(v) {
			out.push(p(format!("must be one of {}", e.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "))));
		}
	if let (Some(min), Some(x)) = (schema.get("minimum").and_then(Value::as_f64), v.as_f64())
		&& x < min {
			out.push(p(format!("must be at least {min}")));
		}
	if let (Some(max), Some(x)) = (schema.get("maximum").and_then(Value::as_f64), v.as_f64())
		&& x > max {
			out.push(p(format!("must be at most {max}")));
		}
	if let Some(o) = v.as_object() {
		let props = schema.get("properties").and_then(Value::as_object);
		for r in required(schema) {
			if !o.contains_key(&r) {
				out.push(Problem::Schema { step, pointer: format!("{pointer}/{r}"), msg: format!("{r} is required") });
			}
		}
		if let Some(props) = props {
			for (k, x) in o {
				match props.get(k) {
					Some(s) => validate(x, s, &format!("{pointer}/{k}"), step, out),
					None if schema.get("additionalProperties") != Some(&Value::Bool(true)) => {
						out.push(Problem::Schema { step, pointer: format!("{pointer}/{k}"), msg: format!("{k} is not a field of this operation") })
					}
					None => {}
				}
			}
		}
	}
}

/// No dot segments, `?`, `#`, `@`, `\`, nor their percent-encoded forms, in any segment.
pub fn safe_path(path: &str) -> Result<(), Problem> {
	let bad = |m: &str| Err(Problem::Path { msg: format!("path {path:?} refused: {m}") });
	if !path.starts_with('/') {
		return bad("it must start with /");
	}
	for c in ['?', '#', '@', '\\'] {
		if path.contains(c) {
			return bad(&format!("it contains {c:?}"));
		}
	}
	let lower = path.to_ascii_lowercase();
	for enc in ["%2e", "%2f", "%3f", "%23", "%40", "%5c", "%25", "%00"] {
		if lower.contains(enc) {
			return bad(&format!("it contains the encoded form {enc}"));
		}
	}
	if path.split('/').any(|s| s == "." || s == "..") {
		return bad("it contains a dot segment");
	}
	Ok(())
}

/// Fill `{param}` segments of a lens path from the step's arguments, each value guarded.
pub fn fill_path(template: &str, args: &Value) -> Result<String, Problem> {
	let mut out = String::new();
	for seg in template.split('/').skip(1) {
		out.push('/');
		match seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
			Some(name) => {
				let v = args.get(name).and_then(Value::as_str).ok_or_else(|| Problem::Path { msg: format!("path parameter {name} has no string value") })?;
				if v.is_empty() || v.contains('/') {
					return Err(Problem::Path { msg: format!("path parameter {name}={v:?} refused: empty or contains /") });
				}
				out.push_str(v);
			}
			None => out.push_str(seg),
		}
	}
	safe_path(&out)?;
	Ok(out)
}

/// Where a missing scope is being asked into.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Into {
	/// One plan's own click: bound to its digest, held in memory, given back when it ends.
	PlanClick,
	/// The standing login.
	Login,
}

/// The escalating scope a consent may not carry, if any. A plan's own click carries every scope
/// the plan needs, an escalating one included: the user's words chose the op that needs it, and
/// the click grants it for that plan only (decision 0004, amended 2026-12-16). The standing login
/// never takes one by derivation; only `clfl login <scope>` names it.
pub fn refused_scope(into: Into, scopes: &BTreeSet<Scope>, escalating: &BTreeSet<Scope>) -> Option<Scope> {
	match into {
		Into::PlanClick => None,
		Into::Login => scopes.iter().find(|s| escalating.contains(*s)).cloned(),
	}
}

pub fn check(p: Plan, rep: &Repertoire, grant: &Grant, escalating: &BTreeSet<Scope>) -> Result<Checked, Vec<Problem>> {
	let mut problems = Vec::new();
	let mut need = BTreeSet::new();
	for (i, s) in p.steps.iter().enumerate() {
		let Some(op) = rep.op(&s.op) else {
			problems.push(Problem::Stale { op: s.name.clone() });
			continue;
		};
		let args = s.args_json();
		validate(&args, &op.input, "", i, &mut problems);
		if let Invocation::Lens { path, .. } = &op.via
			&& let Err(e) = fill_path(path, &args) {
				problems.push(e);
			}
		need.extend(op.needs.iter().flatten().cloned());
	}
	for s in need.iter().filter(|s| escalating.contains(*s) && !grant.scopes.contains(*s)) {
		problems.push(Problem::Escalating { scope: s.clone() });
	}
	let missing: BTreeSet<Scope> = need.iter().filter(|s| !grant.scopes.contains(*s) && !escalating.contains(*s)).cloned().collect();
	if !missing.is_empty() {
		problems.push(Problem::NeedsScope { scopes: missing });
	}
	if problems.is_empty() { Ok(Checked(p)) } else { Err(problems) }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn no_open_object_reaches_the_model() {
		// an MCP tool schema as servers send it: open root, open nested object, object in an array
		let open = json!({"type": "object", "properties": {"zone": {"type": "string"}, "query": {"type": "object"},
			"tags": {"type": "array", "items": {"type": "object"}}, "meta": {"type": ["object", "null"], "properties": {"a": {"type": "string"}}, "additionalProperties": true}}});
		let mut before = Vec::new();
		open_objects(&open, "", &mut before);
		assert_eq!(before.len(), 4, "{before:?}");
		let mut after = Vec::new();
		open_objects(&close(&open), "", &mut after);
		assert!(after.is_empty(), "{after:?}");
		// closing is what validate enforces: an invented key is refused
		let mut p = Vec::new();
		validate(&json!({"query": {"junk": 1}}), &close(&open), "", 0, &mut p);
		assert!(p.iter().any(|x| x.text().contains("junk is not a field")), "{p:?}");
	}

	#[test]
	fn a_plan_click_carries_an_escalating_scope_and_the_login_never_does() {
		let esc = BTreeSet::from(["account-api-tokens.write".to_string()]);
		let asked = BTreeSet::from(["account-api-tokens.write".to_string(), "account:read".to_string()]);
		assert_eq!(refused_scope(Into::PlanClick, &asked, &esc), None);
		assert_eq!(refused_scope(Into::Login, &asked, &esc).as_deref(), Some("account-api-tokens.write"));
		assert_eq!(refused_scope(Into::Login, &BTreeSet::from(["dns.write".to_string()]), &esc), None);
	}

	#[test]
	fn path_guard_table() {
		for ok in ["/zones", "/zones/abc/dns_records", "/accounts/x/workers/scripts/my-worker"] {
			assert!(safe_path(ok).is_ok(), "{ok}");
		}
		for bad in [
			"/zones/x/../../user/tokens",
			"/zones/./x",
			"/zones/x%2e%2e/y",
			"/zones/%2E%2E/user",
			"/zones/x%2fuser",
			"/zones?x=1",
			"/zones#frag",
			"/zones/a@b",
			"/zones\\x",
			"/zones/%252e%252e",
			"zones",
		] {
			assert!(safe_path(bad).is_err(), "{bad}");
		}
		assert!(fill_path("/zones/{zone_id}/dns_records", &json!({"zone_id": ".."})).is_err());
		assert!(fill_path("/zones/{zone_id}/dns_records", &json!({"zone_id": "a/b"})).is_err());
		assert_eq!(fill_path("/zones/{zone_id}/dns_records", &json!({"zone_id": "abc"})).unwrap(), "/zones/abc/dns_records");
	}

	#[test]
	fn schema_subset() {
		let s = json!({"type": "object", "properties": {"zone": {"type": "string"}, "type": {"type": "string", "enum": ["A", "CNAME"]}, "ttl": {"type": "integer", "minimum": 60}}, "required": ["zone"]});
		let mut out = Vec::new();
		validate(&json!({"zone": "x", "type": "CNAME", "ttl": 120}), &s, "", 0, &mut out);
		assert!(out.is_empty(), "{out:?}");
		validate(&json!({"type": "MX", "ttl": 5, "content": "y"}), &s, "", 0, &mut out);
		let msgs: Vec<String> = out.iter().map(Problem::text).collect();
		assert_eq!(msgs.len(), 4, "{msgs:?}");
		assert!(msgs.iter().any(|m| m.contains("/content")));
	}
}
