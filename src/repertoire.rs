//! The repertoire: what the server offers right now, learned at runtime. Nothing here names a
//! server's tool. Cached per server, keyed by a fingerprint of tools/list and lens catalogs.

use crate::auth::{Scope, now};
use crate::lens::{self, Lens};
use crate::mcp::{McpClient, McpError};
use crate::store::{self, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub type OpId = String;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
	Read,
	Write,
	Unknown,
}

impl Effect {
	pub fn writes(self) -> bool {
		self != Effect::Read
	}
	pub fn word(self) -> &'static str {
		match self {
			Effect::Read => "read",
			Effect::Write => "write",
			Effect::Unknown => "unknown",
		}
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Invocation {
	Tool { name: String },
	Lens { tool: String, program: String, method: String, path: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Op {
	pub id: OpId,
	/// What the user sees: a tool name, or `METHOD path`.
	pub name: String,
	pub summary: String,
	/// Tokens the exact and form stages match against.
	pub words: Vec<String>,
	pub input: Value,
	pub effect: Effect,
	pub needs: Option<BTreeSet<Scope>>,
	pub via: Invocation,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub struct Fingerprint(pub String);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Change {
	pub from: String,
	pub to: String,
	pub added: Vec<String>,
	pub removed: Vec<String>,
	pub changed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Repertoire {
	pub server: String,
	pub fingerprint: Fingerprint,
	pub ops: Vec<Op>,
	pub scopes_supported: BTreeSet<Scope>,
	#[serde(skip)]
	pub changed: Option<Change>,
}

impl Repertoire {
	pub fn op(&self, id: &str) -> Option<&Op> {
		self.ops.iter().find(|o| o.id == id)
	}
	/// Some write op is known to need `s` (from discovery, a lens, or a learned refusal).
	pub fn write_capable(&self, s: &str) -> bool {
		self.ops.iter().any(|o| o.effect.writes() && o.needs.as_ref().is_some_and(|n| n.contains(s)))
	}
	/// Give every write tool whose scope nobody stated the one the server's own scope list implies,
	/// so its consent comes before the call and the server never sees a write it would refuse.
	/// A refusal stays the backstop: a scope this does not find is learned from the server's answer.
	pub fn derive_write_needs(&mut self) {
		let supported = self.scopes_supported.clone();
		for op in self.ops.iter_mut().filter(|o| o.needs.is_none() && o.effect.writes() && matches!(o.via, Invocation::Tool { .. })) {
			if let Some(s) = write_scope_for(&op.words, &supported) {
				op.needs = Some(BTreeSet::from([s]));
			}
		}
	}
}

/// The write scope whose subject words are all among an op's words (`dns.write` for
/// update_dns_record, `cache_purge.write` for purge_cache), the most specific one, and only when
/// exactly one is most specific. Structure only: no scope or tool is named here.
pub fn write_scope_for(op_words: &[String], supported: &BTreeSet<Scope>) -> Option<Scope> {
	let stem = |w: &str| if w.len() > 3 { w.strip_suffix('s').unwrap_or(w).to_string() } else { w.to_string() };
	let words: BTreeSet<String> = op_words.iter().map(|w| stem(w)).collect();
	let fits: Vec<(usize, &Scope)> = supported
		.iter()
		.filter_map(|s| {
			let t = tokens(s);
			let (verb, subject) = t.split_last()?;
			(matches!(verb.as_str(), "write" | "edit") && !subject.is_empty() && subject.iter().all(|w| words.contains(&stem(w)))).then_some((subject.len(), s))
		})
		.collect();
	let best = fits.iter().map(|(n, _)| *n).max()?;
	let mut top = fits.iter().filter(|(n, _)| *n == best);
	let one = top.next()?.1.clone();
	top.next().is_none().then_some(one)
}

/// Split a name or sentence into lowercase word tokens: `list_dns_records`, `listDnsRecords` and
/// `List DNS records` all give list, dns, records.
pub fn tokens(s: &str) -> Vec<String> {
	let mut out = Vec::new();
	let mut cur = String::new();
	let mut prev_lower = false;
	for c in s.chars() {
		if c.is_alphanumeric() {
			if c.is_uppercase() && prev_lower && !cur.is_empty() {
				out.push(std::mem::take(&mut cur));
			}
			prev_lower = c.is_lowercase() || c.is_ascii_digit();
			cur.extend(c.to_lowercase());
		} else {
			if !cur.is_empty() {
				out.push(std::mem::take(&mut cur));
			}
			prev_lower = false;
		}
	}
	if !cur.is_empty() {
		out.push(cur);
	}
	out
}

pub fn effect_of_tool(t: &Value) -> Effect {
	let a = t.get("annotations");
	match a.and_then(|a| a.get("readOnlyHint")).and_then(Value::as_bool) {
		Some(true) => Effect::Read,
		Some(false) => Effect::Write,
		None if a.and_then(|a| a.get("destructiveHint")).and_then(Value::as_bool) == Some(true) => Effect::Write,
		None => Effect::Unknown,
	}
}

fn op_from_tool(t: &Value) -> Option<Op> {
	let name = t.get("name")?.as_str()?.to_string();
	Some(Op {
		id: format!("tool:{name}"),
		summary: t.get("description").and_then(Value::as_str).unwrap_or_default().lines().next().unwrap_or_default().to_string(),
		words: tokens(&name),
		input: t.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object"})),
		effect: effect_of_tool(t),
		needs: None,
		via: Invocation::Tool { name: name.clone() },
		name,
	})
}

fn ops_from_catalog(l: &Lens, cat: &[Value]) -> Vec<Op> {
	let Some(inv) = &l.invoke else { return Vec::new() };
	cat.iter()
		.filter_map(|e| {
			let method = e.get("method")?.as_str()?.to_uppercase();
			let path = e.get("path")?.as_str()?.to_string();
			let summary = e.get("summary").and_then(Value::as_str).unwrap_or_default().to_string();
			let params: Vec<String> = path.split('/').filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}'))).map(String::from).collect();
			let mut props = serde_json::Map::new();
			// the server's own word on each path parameter ("Identifier"): the id rule reads it
			let described = e.get("params").and_then(Value::as_object);
			for p in &params {
				let mut s = json!({"type": "string"});
				if let Some(d) = described.and_then(|m| m.get(p)).and_then(Value::as_str).filter(|d| !d.trim().is_empty()) {
					s["description"] = json!(d);
				}
				props.insert(p.clone(), s);
			}
			// query and body are closed objects of the operation's declared fields: an open object
			// lets a constrained decoder write invented keys until max tokens
			for part in ["query", "body"] {
				let fields: serde_json::Map<String, Value> = e
					.get(part)
					.and_then(Value::as_object)
					.map(|m| m.iter().map(|(k, t)| (k.clone(), json!({"type": t.as_str().unwrap_or("string")}))).collect())
					.unwrap_or_default();
				if !fields.is_empty() {
					props.insert(part.into(), json!({"type": "object", "properties": fields, "additionalProperties": false}));
				}
			}
			let mut words = tokens(&summary);
			for seg in path.split('/').filter(|s| !s.starts_with('{')) {
				words.extend(tokens(seg));
			}
			words.dedup();
			let needs = match (&l.scope_map, e.get("group").and_then(Value::as_str)) {
				(lens::ScopeMapSpec::Same, Some(g)) => Some(BTreeSet::from([g.to_string()])),
				_ => None,
			};
			Some(Op {
				id: format!("{}:{method} {path}", l.name),
				name: format!("{method} {path}"),
				summary,
				words,
				input: json!({"type": "object", "properties": props, "required": params, "additionalProperties": false}),
				effect: if method == "GET" || method == "HEAD" { Effect::Read } else { Effect::Write },
				needs,
				via: Invocation::Lens { tool: inv.tool.clone(), program: inv.id.clone(), method, path },
			})
		})
		.collect()
}

/// One catalog entry as an object; `[method, path, summary, query, body, params]` is the compact
/// form, where query and body map each declared field name to its JSON type and params maps each
/// path parameter to the spec's description of it.
fn entry(e: &Value) -> Option<Value> {
	match e {
		Value::Object(_) => Some(e.clone()),
		Value::Array(a) => Some(json!({"method": a.first()?, "path": a.get(1)?, "summary": a.get(2).cloned().unwrap_or(Value::Null),
			"query": a.get(3).cloned().unwrap_or(Value::Null), "body": a.get(4).cloned().unwrap_or(Value::Null), "params": a.get(5).cloned().unwrap_or(Value::Null)})),
		_ => None,
	}
}

/// Read the whole catalog. A failed or truncated reply gives an empty catalog (nothing is cached),
/// never a silently partial one.
async fn fetch_catalog(mcp: &mut McpClient, spec: &lens::CatalogSpec) -> Result<Vec<Value>, McpError> {
	let mut args = spec.args.clone();
	args.insert(spec.arg.clone(), Value::String(spec.program.clone()));
	let out = mcp.call_tool(&spec.tool, &Value::Object(args)).await?;
	if out.is_error || out.text.contains("--- TRUNCATED ---") {
		return Ok(Vec::new());
	}
	let v = out.structured.clone().map(|s| s.get("result").cloned().unwrap_or(s)).or_else(|| serde_json::from_str(&out.text).ok());
	Ok(v.and_then(|v| v.as_array().map(|a| a.iter().filter_map(entry).collect())).unwrap_or_default())
}

#[derive(Serialize, Deserialize)]
struct CatalogCache {
	at: u64,
	/// Digest of the program that read it: a lens whose program changed reads the catalog again.
	#[serde(default)]
	program: String,
	entries: Vec<Value>,
}

fn digest(v: &impl Serialize) -> String {
	store::hex(&Sha256::digest(serde_json::to_vec(v).expect("json")))
}

/// Read the repertoire from the server, compare it with the cached one, and cache it.
pub async fn discover(mcp: &mut McpClient, lens: Option<&Lens>, cache: &Store, scopes_supported: BTreeSet<Scope>) -> Result<Repertoire, McpError> {
	mcp.initialize().await?;
	let tools = mcp.list_tools().await?;
	let mut ops: Vec<Op> = tools.iter().filter_map(op_from_tool).collect();
	let mut catalog_digest = String::new();
	if let Some(l) = lens
		&& let Some(spec) = &l.catalog
			&& tools.iter().any(|t| t.get("name").and_then(Value::as_str) == Some(spec.tool.as_str())) {
				let p = cache.cache_file(&format!("catalog-{}", l.name));
				let prog = digest(&json!([spec.program, spec.args]));
				let cached: Option<CatalogCache> = store::read_json(&p).filter(|c: &CatalogCache| now() < c.at + spec.ttl && c.program == prog);
				let entries = match cached {
					Some(c) => c.entries,
					None => {
						let entries = fetch_catalog(mcp, spec).await?;
						if !entries.is_empty() {
							store::write_json(&p, &CatalogCache { at: now(), program: prog, entries: entries.clone() })?;
						}
						entries
					}
				};
				catalog_digest = digest(&entries);
				ops.extend(ops_from_catalog(l, &entries));
			}
	let mut canon: Vec<&Value> = tools.iter().collect();
	canon.sort_by_key(|t| t.get("name").and_then(Value::as_str).unwrap_or_default().to_string());
	let fp = Fingerprint(digest(&json!([canon, catalog_digest]))[..16].to_string());
	let mut rep = Repertoire { server: cache.server(), fingerprint: fp, ops, scopes_supported, changed: None };
	let path = cache.cache_file("repertoire");
	if let Some(old) = store::read_json::<Repertoire>(&path)
		&& old.server == rep.server && old.fingerprint != rep.fingerprint {
			rep.changed = Some(diff(&old, &rep));
		}
	store::write_json(&path, &rep)?;
	Ok(rep)
}

pub fn diff(old: &Repertoire, new: &Repertoire) -> Change {
	let m = |r: &Repertoire| r.ops.iter().map(|o| (o.name.clone(), digest(&json!([o.input, o.effect, o.summary])))).collect::<BTreeMap<_, _>>();
	let (a, b) = (m(old), m(new));
	Change {
		from: old.fingerprint.0.clone(),
		to: new.fingerprint.0.clone(),
		added: b.keys().filter(|k| !a.contains_key(*k)).cloned().collect(),
		removed: a.keys().filter(|k| !b.contains_key(*k)).cloned().collect(),
		changed: a.iter().filter(|(k, v)| b.get(*k).is_some_and(|w| w != *v)).map(|(k, _)| k.clone()).collect(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn tokens_split_every_way() {
		assert_eq!(tokens("list_dns_records"), ["list", "dns", "records"]);
		assert_eq!(tokens("listDnsRecords"), ["list", "dns", "records"]);
		assert_eq!(tokens("List DNS records"), ["list", "dns", "records"]);
		assert_eq!(tokens("/zones/{zone_id}/dns_records"), ["zones", "zone", "id", "dns", "records"]);
	}
	#[test]
	fn write_scope_from_the_scope_list() {
		let sup: BTreeSet<Scope> = ["zone.read", "dns.read", "dns.write", "cache_purge.write", "account-api-tokens.write", "dns_records.write"].map(String::from).into();
		let w = |n: &str| write_scope_for(&tokens(n), &sup);
		assert_eq!(w("update_dns_record"), Some("dns_records.write".into()), "the most specific subject wins");
		assert_eq!(w("purge_cache"), Some("cache_purge.write".into()));
		assert_eq!(w("restart_worker"), None, "no scope fits: the refusal teaches it");
		let sup: BTreeSet<Scope> = ["dns.write", "dns.edit"].map(String::from).into();
		assert_eq!(write_scope_for(&tokens("update_dns_record"), &sup), None, "a tie is not a guess");
	}
	#[test]
	fn effects_from_annotations() {
		assert_eq!(effect_of_tool(&json!({"annotations": {"readOnlyHint": true}})), Effect::Read);
		assert_eq!(effect_of_tool(&json!({"annotations": {"readOnlyHint": false}})), Effect::Write);
		assert_eq!(effect_of_tool(&json!({})), Effect::Unknown);
		assert!(Effect::Unknown.writes());
	}
	#[test]
	fn catalog_ops_are_closed_with_their_real_fields() {
		let l = lens::find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/nonexistent")).unwrap();
		let e = entry(&json!(["GET", "/zones", "List Zones", {"name": "string", "page": "number"}, {}])).unwrap();
		let ops = ops_from_catalog(&l, &[e, json!({"method": "POST", "path": "/zones/{zone_id}/purge_cache", "summary": "Purge"})]);
		for op in &ops {
			let mut open = Vec::new();
			crate::guard::open_objects(&crate::guard::close(&op.input), "", &mut open);
			assert!(open.is_empty(), "{}: {open:?}", op.name);
			let mut raw = Vec::new();
			crate::guard::open_objects(&op.input, "", &mut raw);
			assert!(raw.is_empty(), "{} is open before close: {raw:?}", op.name);
		}
		assert_eq!(ops[0].input["properties"]["query"]["properties"]["name"]["type"], "string");
		assert_eq!(ops[0].input["properties"]["query"]["additionalProperties"], false);
		assert!(ops[1].input["properties"].get("body").is_none(), "no declared body fields, no body");
		let e = entry(&json!(["GET", "/zones/{zone_id}/settings/{setting_id}", "Get setting", {}, {}, {"zone_id": "Identifier", "setting_id": "Setting name"}])).unwrap();
		let op = &ops_from_catalog(&l, &[e])[0];
		assert_eq!(op.input["properties"]["zone_id"]["description"], "Identifier");
		assert_eq!(op.input["properties"]["setting_id"]["description"], "Setting name");
	}
	#[test]
	fn catalog_ops_from_a_lens() {
		let l = crate::lens::find("https://mcp.cloudflare.com/mcp", std::path::Path::new("/x")).unwrap();
		let ops = ops_from_catalog(&l, &[json!({"method": "get", "path": "/zones/{zone_id}/dns_records", "summary": "List DNS Records", "group": "DNS Read"})]);
		assert_eq!(ops[0].name, "GET /zones/{zone_id}/dns_records");
		assert_eq!(ops[0].effect, Effect::Read);
		assert_eq!(ops[0].input["required"], json!(["zone_id"]));
		assert!(ops[0].needs.is_none());
	}
}
