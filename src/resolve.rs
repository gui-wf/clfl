//! The input-tolerance cascade: history, exact, form, meaning, decision, generative. Each stage
//! returns evidence; admission decides. Cheapest first, and a stage that has no engine is skipped
//! with its reason shown.

use crate::admit::{Admission, Choice, Outcome, Question, Then, form_score};
use crate::engine::{AnyEngine, Engine, EngineGap};
use crate::error::ClflError;
use crate::guard;
use crate::history::{self, History};
use crate::lens::Lookup;
use crate::plan::{Arg, Plan, Provenance};
use crate::repertoire::{Effect, Invocation, Op, OpId, Repertoire, tokens};
use crate::store::{self, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct Input {
	pub words: Vec<String>,
	pub raw: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StageId {
	Chosen,
	History,
	Exact,
	Form,
	Generate,
}

#[derive(Debug, Clone)]
pub struct Candidate {
	pub op: OpId,
	pub covered: usize,
	pub of: usize,
	pub notes: Vec<String>,
	pub used: Vec<usize>,
	pub form: bool,
	/// The op's content words the user did not say (normalised).
	pub missed: Vec<String>,
}

/// Read verbs that a person leaves unsaid: "dns records" lists them.
const IMPLIED_READ: &[&str] = &["list", "get", "show", "read", "fetch", "view", "describe"];
const STOP: &[&str] = &["a", "an", "the", "of", "for", "to", "in", "on", "by", "and", "or", "with", "from", "at", "my", "all", "me", "please", "this", "that", "is", "are", "i", "want", "do"];

/// Singular, lowercase. Plurals are the commonest near-exact form ("zones" for zone).
pub fn norm(w: &str) -> String {
	let w = w.to_lowercase();
	if w.len() > 4 && w.ends_with("ies") {
		format!("{}y", &w[..w.len() - 3])
	} else if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
		w[..w.len() - 1].to_string()
	} else {
		w
	}
}

/// The words of an op a person must say: its name's tokens (a lens op: its summary), minus stop
/// words, minus an implied read verb. Pairs of (as written, normalised).
pub fn content_pairs(op: &Op) -> Vec<(String, String)> {
	let src = match op.via {
		Invocation::Tool { .. } => tokens(&op.name),
		Invocation::Lens { .. } => tokens(&op.summary),
	};
	let mut seen = BTreeSet::new();
	src.into_iter()
		.filter(|w| !STOP.contains(&w.as_str()))
		.filter(|w| !(op.effect == Effect::Read && IMPLIED_READ.contains(&w.as_str())))
		.filter(|w| seen.insert(norm(w)))
		.map(|w| {
			let n = norm(&w);
			(w, n)
		})
		.collect()
}

pub fn content_words(op: &Op) -> Vec<String> {
	content_pairs(op).into_iter().map(|p| p.1).collect()
}

/// Rows of a read result: the value if it is an array of objects, else the first such array
/// among its fields.
pub fn rows(v: &Value) -> Vec<Map<String, Value>> {
	let arr = match v {
		Value::Array(a) => Some(a),
		Value::Object(o) => o.values().find_map(|x| x.as_array().filter(|a| a.iter().any(Value::is_object))),
		_ => None,
	};
	arr.map(|a| a.iter().filter_map(|x| x.as_object().cloned()).collect()).unwrap_or_default()
}

/// Names seen in earlier reads, by kind: the rows of `list_zones` are kind `zone`. Value typos
/// ("skyisnt.blu") are read against these.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Seen(pub BTreeMap<String, BTreeSet<String>>);

pub fn kind_of(op: &Op) -> String {
	content_words(op).join("_")
}

/// The kind a field holds: `zone`, `zone_id` and `zone_name` all hold zones.
fn field_kind(field: &str) -> String {
	let t: Vec<String> = tokens(field).into_iter().filter(|w| w != "id" && w != "name").map(|w| norm(&w)).collect();
	t.join("_")
}

impl Seen {
	pub fn load(st: &Store) -> Seen {
		store::read_json(&st.cache_file("seen")).unwrap_or_default()
	}
	pub fn remember(&mut self, st: &Store, op: &Op, value: &Value) -> Result<(), ClflError> {
		let kind = kind_of(op);
		if kind.is_empty() {
			return Ok(());
		}
		let names: Vec<String> = rows(value).iter().filter_map(|r| r.get("name").or_else(|| r.get("id")).and_then(Value::as_str).map(String::from)).collect();
		if names.is_empty() {
			return Ok(());
		}
		self.0.entry(kind).or_default().extend(names);
		store::write_json(&st.cache_file("seen"), self)
	}
	/// Names the server itself listed, in a refusal that names what it does know (open.md #18).
	pub fn learn(&mut self, st: &Store, kind: &str, names: &[String]) -> Result<(), ClflError> {
		if kind.is_empty() || names.is_empty() {
			return Ok(());
		}
		self.0.entry(kind.to_string()).or_default().extend(names.iter().cloned());
		store::write_json(&st.cache_file("seen"), self)
	}
	fn for_field(&self, field: &str) -> Option<&BTreeSet<String>> {
		let k = field_kind(field);
		if k.is_empty() { None } else { self.0.get(&k) }
	}
}

pub struct Context<'a> {
	pub input: &'a Input,
	pub rep: &'a Repertoire,
	pub history: &'a History,
	pub engine: &'a AnyEngine,
	pub seen: &'a Seen,
	/// An operation the user already chose (an answered question).
	pub chosen: Option<OpId>,
	/// Keys the user already said how to read (`znoe` is `zone`).
	pub renames: BTreeMap<String, String>,
	/// The lens's reads that fill a parameter the words left open.
	pub lookups: &'a [Lookup],
	/// Values a lookup read already found, by key.
	pub filled: BTreeMap<String, Arg>,
	/// Keys whose lookup read failed: they fall back to the model and the question.
	pub no_lookup: BTreeSet<String>,
}

/// A parameter a read can fill: the outcome that asks the caller to run that read
/// (`Outcome::Lookup`). The caller picks the row with `pick` and says the words again.
#[derive(Debug, Clone)]
pub struct Pending {
	pub op: OpId,
	/// The arguments the words already filled.
	pub args: BTreeMap<String, Arg>,
	pub key: String,
	pub lookup: Lookup,
	pub read: OpId,
	pub read_args: BTreeMap<String, Arg>,
	/// The user's words that may name the row: the words left over, and a word read as a name
	/// inside it ("api.skyisnt.blue" named the zone and also names the record).
	pub words: Vec<String>,
	pub notes: Vec<String>,
}

/// What a lookup read's rows say about the user's words.
#[derive(Debug, Clone, PartialEq)]
pub enum Picked {
	/// One row, and how the words (or its being the only one) chose it.
	One { row: Map<String, Value>, how: String },
	/// Several rows fit, or none: the question offers these.
	Ask { rows: Vec<Map<String, Value>>, why: String },
	/// No word names a row and the lookup runs a read once per row: these, and the words left.
	Each { rows: Vec<Map<String, Value>>, words: Vec<String> },
}

/// How well word `w` names the value `v` of a row: exact 4, first label 3 (`blog` names
/// blog.abicoca.pt), a name inside the word 2 (`api.skyisnt.blue` is inside skyisnt.blue), form 1
/// (`skyisnt.blu`), else 0. The score is the form evidence for class 1.
fn names(w: &str, v: &str) -> (u8, f64) {
	let (w, v) = (w.to_lowercase(), v.to_lowercase());
	if w == v {
		(4, 1.0)
	} else if v.starts_with(&format!("{w}.")) {
		(3, 1.0)
	} else if w.ends_with(&format!(".{v}")) {
		(2, 1.0)
	} else if let Some(s) = form_score(&w, &v) {
		(1, s)
	} else {
		(0, 0.0)
	}
}

/// Which rows the words name. A word that names some row narrows to the rows it names best; the
/// words together keep the rows every naming word names. A word that names no row but is a part of
/// some row's name ("antigo" in blog-antigo) makes it a question: the words may mean that row.
pub fn pick(l: &Lookup, rows: &[Map<String, Value>], words: &[String]) -> Picked {
	let vals = |r: &Map<String, Value>| -> Vec<String> { l.by.iter().filter_map(|f| r.get(f).and_then(Value::as_str).map(String::from)).collect() };
	let mut keep: Vec<usize> = (0..rows.len()).collect();
	let mut said: Vec<String> = Vec::new();
	let mut left: Vec<String> = Vec::new();
	let mut part_of: Vec<String> = Vec::new();
	for w in words {
		let score: Vec<(u8, f64)> = rows.iter().map(|r| vals(r).iter().map(|v| names(w, v)).max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))).unwrap_or((0, 0.0))).collect();
		let best = score.iter().copied().max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))).unwrap_or((0, 0.0));
		if best.0 == 0 {
			let wl = w.to_lowercase();
			if rows.iter().any(|r| vals(r).iter().any(|v| value_tokens(v).contains(&wl))) {
				part_of.push(w.clone());
			} else {
				left.push(w.clone());
			}
			continue;
		}
		keep.retain(|&i| score[i] == best);
		said.push(match best.0 {
			4 => format!("\"{w}\""),
			3 => format!("\"{w}\" (its first label)"),
			2 => format!("\"{w}\" (a name inside it)"),
			_ => format!("\"{w}\" (form {:.2})", best.1),
		});
	}
	let all = || rows.to_vec();
	if !part_of.is_empty() {
		let mut r: Vec<Map<String, Value>> = rows.iter().enumerate().filter(|(i, r)| keep.contains(i) || vals(r).iter().any(|v| part_of.iter().any(|w| value_tokens(v).contains(&w.to_lowercase())))).map(|(_, r)| r.clone()).collect();
		r.dedup();
		return Picked::Ask { rows: r, why: format!("{} is part of a name, so more than one fits", part_of.join(" ")) };
	}
	if said.is_empty() {
		if !l.named && rows.len() == 1 {
			return Picked::One { row: rows[0].clone(), how: "the only one".into() };
		}
		if l.each {
			return Picked::Each { rows: all(), words: left };
		}
		return Picked::Ask { rows: all(), why: if rows.is_empty() { "the read found none".into() } else { "your words name none of them".into() } };
	}
	match keep.len() {
		1 => Picked::One { row: rows[keep[0]].clone(), how: format!("named by {}", said.join(" and ")) },
		0 => Picked::Ask { rows: all(), why: format!("no one row fits {}", said.join(" and ")) },
		n => Picked::Ask { rows: keep.iter().map(|&i| rows[i].clone()).collect(), why: format!("{n} fit {}", said.join(" and ")) },
	}
}

type Split = (Vec<(usize, String)>, Vec<(String, String)>);

fn split(words: &[String]) -> Split {
	let mut free = Vec::new();
	let mut kv = Vec::new();
	for (i, w) in words.iter().enumerate() {
		match w.split_once('=') {
			Some((k, v)) if !k.is_empty() => kv.push((k.to_string(), v.to_string())),
			_ => free.push((i, w.clone())),
		}
	}
	(free, kv)
}

/// Exact and form evidence for one op: which of its words the user said, and how.
fn lexical(op: &Op, free: &[(usize, String)]) -> Candidate {
	let pairs = content_pairs(op);
	let mut used: Vec<usize> = Vec::new();
	let mut notes = Vec::new();
	let mut covered = 0;
	let mut form = false;
	let mut missed = Vec::new();
	for (orig, n) in &pairs {
		let best = free
			.iter()
			.filter(|(i, _)| !used.contains(i))
			.filter_map(|(i, w)| {
				let wn = norm(w);
				if wn == *n { Some((1.0, *i, w)) } else { form_score(&wn, n).map(|s| (s, *i, w)) }
			})
			.max_by(|a, b| a.0.total_cmp(&b.0));
		if let Some((s, i, w)) = best {
			covered += 1;
			used.push(i);
			if s < 1.0 {
				form = true;
				notes.push(format!("\"{w}\" read as {orig} (form {s:.2})"));
			}
		} else {
			missed.push(n.clone());
		}
	}
	Candidate { op: op.id.clone(), covered, of: pairs.len(), notes, used, form, missed }
}

fn new_question(said: &[String], text: String, choices: Vec<(String, Then)>, notes: Vec<String>) -> Question {
	Question {
		id: format!("q{}", store::random_hex(2)),
		said: said.to_vec(),
		text,
		choices: choices.into_iter().enumerate().map(|(i, (t, then))| Choice { n: i + 1, text: t, then }).collect(),
		notes,
	}
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
	let (mut d, mut na, mut nb) = (0.0, 0.0, 0.0);
	for (x, y) in a.iter().zip(b) {
		d += x * y;
		na += x * x;
		nb += y * y;
	}
	if na == 0.0 || nb == 0.0 { 0.0 } else { d / (na.sqrt() * nb.sqrt()) }
}

/// Stage 3: a shortlist by meaning. It never admits on its own (eval/tolerance: bands overlap).
/// The ask and its rewrite into Cloudflare's words are ranked apart and fused by reciprocal rank
/// (eval/decide/RESULTS-xp.md). Returns the top 10, which the generative pick reads.
/// Without a rewrite the ask alone ranks, and the note says so.
async fn meaning(cx: &Context<'_>, notes: &mut Vec<String>) -> Result<Vec<OpId>, EngineGap> {
	let rewrite = match cx.engine.rewrite(&cx.input.raw).await {
		Ok(r) => Some(r),
		Err(g) => {
			notes.push(g.note("a rewrite"));
			None
		}
	};
	let lead: Vec<String> = std::iter::once(cx.input.raw.clone()).chain(rewrite.clone()).collect();
	let texts: Vec<String> = lead.iter().cloned().chain(cx.rep.ops.iter().map(|o| format!("{}: {}", o.name, o.summary))).collect();
	let v = cx.engine.embed(&texts).await?;
	if v.len() != texts.len() {
		return Err(EngineGap::Failed("embed returned the wrong count".into()));
	}
	let ops = &v[lead.len()..];
	Ok(fuse(&v[..lead.len()], ops).into_iter().take(10).map(|i| cx.rep.ops[i].id.clone()).collect())
}

/// Reciprocal-rank fusion (k = 60) of one cosine ranking per query vector; indices into `ops`, best first.
fn fuse(queries: &[Vec<f32>], ops: &[Vec<f32>]) -> Vec<usize> {
	let mut score = vec![0.0f64; ops.len()];
	for q in queries {
		let mut order: Vec<(f32, usize)> = ops.iter().enumerate().map(|(i, e)| (cosine(q, e), i)).collect();
		order.sort_by(|a, b| b.0.total_cmp(&a.0));
		for (rank, (_, i)) in order.into_iter().enumerate() {
			score[i] += 1.0 / (60.0 + rank as f64);
		}
	}
	let mut idx: Vec<usize> = (0..ops.len()).collect();
	idx.sort_by(|a, b| score[*b].total_cmp(&score[*a]));
	idx
}

fn coerce(v: &str, schema: Option<&Value>) -> Value {
	match schema.and_then(|s| s.get("type")).and_then(Value::as_str) {
		Some("integer") => v.parse::<i64>().map(Value::from).unwrap_or_else(|_| Value::String(v.into())),
		Some("number") => v.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number).unwrap_or_else(|| Value::String(v.into())),
		Some("boolean") => match v.to_lowercase().as_str() {
			"true" | "yes" | "on" | "sim" => Value::Bool(true),
			"false" | "no" | "off" | "nao" => Value::Bool(false),
			_ => Value::String(v.into()),
		},
		Some("object") | Some("array") => serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.into())),
		_ => Value::String(v.into()),
	}
}

/// After the server listed the `kind` names it knows, read each typed value of that kind in a
/// read plan against them, at the same form bar as any seen value. True when a value changed, so
/// the read can run again; a value with no close name stays, and the refusal stands.
pub fn reread(plan: &mut Plan, kind: &str, names: &[String]) -> bool {
	if plan.writes() {
		return false;
	}
	let mut changed = false;
	for step in &mut plan.steps {
		for (field, arg) in step.args.iter_mut() {
			let said = match (&arg.from, arg.value.as_str()) {
				(Provenance::Typed, Some(v)) => v.to_string(),
				(Provenance::Form { said, .. }, Some(_)) => said.clone(),
				_ => continue,
			};
			if field_kind(field) != kind || names.contains(&said) {
				continue;
			}
			let best = match inside(&said, names) {
				Some(n) => Some((1.0, n)),
				None => names.iter().filter_map(|n| form_score(&said, n).map(|s| (s, n))).max_by(|a, b| a.0.total_cmp(&b.0)),
			};
			if let Some((s, n)) = best {
				let why = if s == 1.0 { "a name inside it".to_string() } else { format!("form {s:.2}") };
				plan.notes.push(format!("\"{said}\" read as {n} ({why}, against the {kind}s the server listed)"));
				arg.value = Value::String(n.clone());
				arg.from = Provenance::Form { said, score: (s * 1000.0).round() / 1000.0 };
				changed = true;
			}
		}
	}
	if changed && plan.steps.len() == 1 {
		plan.reading = crate::plan::step_line(&plan.steps[0]);
	}
	changed
}

/// A word that reads as a value, not as prose: it holds something other than letters
/// (`abicoca.pt`, `lifeq-demo`, `192.0.2.1`). "whole" in "purge whole cache abicoca.pt" does not.
fn value_shaped(w: &str) -> bool {
	w.chars().any(|c| !c.is_alphabetic())
}

/// A value as the user would type it after `key=`.
fn show(v: &Value) -> String {
	v.as_str().map(String::from).unwrap_or_else(|| v.to_string())
}

/// The lowercase alphanumeric runs of a value or a word: "always_use_https" and "always use https" agree.
fn value_tokens(s: &str) -> Vec<String> {
	s.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_lowercase).collect()
}

/// The model-filled keys whose value is a contiguous run of the tokens of `left` (the words that
/// neither named the operation nor filled another argument), each with the words it came from. A run
/// two keys both claim grounds neither. Everything else the model wrote is not the user's.
pub fn grounded(values: &BTreeMap<String, Value>, left: &[String]) -> BTreeMap<String, String> {
	let lt: Vec<(usize, String)> = left.iter().enumerate().flat_map(|(i, w)| value_tokens(w).into_iter().map(move |t| (i, t))).collect();
	let mut spans: BTreeMap<&String, (BTreeSet<usize>, BTreeSet<usize>)> = BTreeMap::new();
	for (k, v) in values {
		let vt = match v {
			Value::String(s) => value_tokens(s),
			Value::Number(_) | Value::Bool(_) => value_tokens(&v.to_string()),
			_ => continue,
		};
		if vt.is_empty() || vt.len() > lt.len() {
			continue;
		}
		let (mut pos, mut words) = (BTreeSet::new(), BTreeSet::new());
		for i in 0..=lt.len() - vt.len() {
			if lt[i..i + vt.len()].iter().map(|x| &x.1).eq(vt.iter()) {
				pos.extend(i..i + vt.len());
				words.extend(lt[i..i + vt.len()].iter().map(|x| x.0));
			}
		}
		if !pos.is_empty() {
			spans.insert(k, (pos, words));
		}
	}
	spans
		.iter()
		.filter(|(k, (p, _))| !spans.iter().any(|(j, (q, _))| j != *k && !p.is_disjoint(q)))
		.map(|(k, (_, w))| ((*k).clone(), w.iter().map(|&i| left[i].as_str()).collect::<Vec<_>>().join(" ")))
		.collect()
}

/// Whether a parameter holds an identifier. The server's own description decides when it gives one
/// ("Identifier", "The zone ID": yes; "Setting name": no); without one, the key's name (`id`, `*_id`).
pub fn is_id(key: &str, schema: Option<&Value>) -> bool {
	match schema.and_then(|s| s.get("description")).and_then(Value::as_str).filter(|d| !d.trim().is_empty()) {
		Some(d) => value_tokens(d).iter().any(|w| matches!(w.as_str(), "identifier" | "id" | "uuid")),
		None => key == "id" || key.ends_with("_id"),
	}
}

/// A key that holds an identifier (`is_id`): the user's words "blog" or "198.51.100.4" name a
/// thing, not its id, so a model may put there only an id-shaped token (6 or more letters, digits, - or
/// _, with a digit), words joined by _, or a value seen for the key's kind (a zone name the lens looks up). Other keys pass.
fn admits_id(key: &str, schema: Option<&Value>, v: &Value, seen: &Seen) -> bool {
	if !is_id(key, schema) {
		return true;
	}
	let Some(s) = v.as_str() else { return false };
	let shaped = s.len() >= 6 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && s.chars().any(|c| c.is_ascii_digit());
	// the user's words joined as an identifier: "always use https" as always_use_https
	let spelled = s.contains('_') && s.split('_').all(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
	shaped || spelled || seen.for_field(key).is_some_and(|k| k.contains(s))
}

/// Words the repertoire uses to name operations ("zones" in "list my zones"): they say which
/// operation, so they are not counted as values that could fill a parameter.
fn vocabulary(rep: &Repertoire) -> BTreeSet<String> {
	rep.ops.iter().flat_map(content_words).collect()
}

/// Required parameters of `c`'s op that neither a key=value nor a leftover value word can fill.
/// Used to rank candidates that cover the same words (open.md #17): `GET /zones` needs nothing,
/// `GET /accounts/{account_id}/rules/lists` needs an account the words never give.
fn unfillable(op: &Op, c: &Candidate, free: &[(usize, String)], kv: &[(String, String)], vocab: &BTreeSet<String>) -> usize {
	let props = op.input.get("properties").and_then(Value::as_object);
	let named = |p: &String| kv.iter().any(|(k, _)| k == p);
	let need = crate::guard::required(&op.input).iter().filter(|p| !named(p)).count();
	let loose_keys = kv.iter().filter(|(k, _)| !props.is_some_and(|m| m.contains_key(k))).count();
	let values = free
		.iter()
		.filter(|(i, _)| !c.used.contains(i))
		.map(|(_, w)| w.to_lowercase())
		.filter(|w| !STOP.contains(&w.as_str()) && !IMPLIED_READ.contains(&w.as_str()) && !vocab.contains(&norm(w)))
		.count();
	need.saturating_sub(values + loose_keys)
}

/// A name inside one of `names` ("lifeq-demo.skyisnt.blue" is inside the zone skyisnt.blue):
/// the longest of `names` that `said` ends with after a dot. An agent asking about a record often
/// names the record where the zone goes.
fn inside<'a>(said: &str, names: impl IntoIterator<Item = &'a String>) -> Option<&'a String> {
	let s = said.to_lowercase();
	names.into_iter().filter(|n| s.ends_with(&format!(".{}", n.to_lowercase()))).max_by_key(|n| n.len())
}

/// A value typed for `field`, read against names seen for its kind.
fn read_value(field: &str, v: &str, seen: &Seen, notes: &mut Vec<String>) -> (String, Provenance) {
	if let Some(known) = seen.for_field(field)
		&& !known.contains(v) {
			if let Some(k) = inside(v, known.iter()) {
				notes.push(format!("\"{v}\" read as {k} (a name inside it)"));
				return (k.clone(), Provenance::Form { said: v.into(), score: 1.0 });
			}
			let best = known.iter().filter_map(|k| form_score(v, k).map(|s| (s, k))).max_by(|a, b| a.0.total_cmp(&b.0));
			if let Some((s, k)) = best {
				notes.push(format!("\"{v}\" read as {k} (form {s:.2})"));
				return (k.clone(), Provenance::Form { said: v.into(), score: (s * 1000.0).round() / 1000.0 });
			}
		}
	(v.into(), Provenance::Typed)
}

/// The one word of `c`'s op the user left unsaid, when the rest of the words imply it (open.md #24):
/// "delete the www record of abicoca.pt" leaves out "dns" of Delete DNS Record. It is implied when
/// it qualifies a word the user did say, before it in one segment of the op's own path (`dns_records`:
/// dns before record; "show dns entries" leaves out the noun, and stays near), and a word left over names a value seen for one of the op's required
/// parameters (abicoca.pt, a zone): the user named the thing that holds it. A word left over that
/// the repertoire uses to name operations ("add" in "add a TXT record to ...") says the user meant
/// another one, so nothing is implied. Returns the note, or None.
fn implied(op: &Op, c: &Candidate, free: &[(usize, String)], seen: &Seen, vocab: &BTreeSet<String>) -> Option<String> {
	let [gone] = c.missed.as_slice() else { return None };
	if c.covered == 0 {
		return None;
	}
	let other = |w: &str| {
		let l = w.to_lowercase();
		!STOP.contains(&l.as_str()) && !IMPLIED_READ.contains(&l.as_str()) && vocab.contains(&norm(&l))
	};
	if free.iter().any(|(i, w)| !c.used.contains(i) && other(w)) {
		return None;
	}
	let said: Vec<String> = content_words(op).into_iter().filter(|w| w != gone).collect();
	let path = match &op.via {
		Invocation::Lens { path, .. } => path.clone(),
		Invocation::Tool { name } => name.clone(),
	};
	let seg = path.split('/').filter(|s| !s.starts_with('{')).find(|s| {
		let t: Vec<String> = tokens(s).iter().map(|w| norm(w)).collect();
		// the unsaid word qualifies a said one after it (dns before records), never the noun itself
		t.iter().position(|w| w == gone).is_some_and(|g| t[g + 1..].iter().any(|w| said.contains(w)))
	})?;
	let value = free.iter().filter(|(i, _)| !c.used.contains(i)).find_map(|(_, w)| {
		guard::required(&op.input).iter().find_map(|p| {
			let known = seen.for_field(p)?;
			let wl = w.to_lowercase();
			known.iter().find(|k| k.to_lowercase() == wl).or_else(|| inside(w, known.iter())).map(|k| (w.clone(), k.clone(), field_kind(p)))
		})
	})?;
	let (w, k, kind) = value;
	let named = if w.to_lowercase() == k.to_lowercase() { format!("\"{w}\" names the {kind} {k}") } else { format!("\"{w}\" names a name inside the {kind} {k}") };
	Some(format!("\"{gone}\" taken as said: {named}, and {seg} is what the op reads or changes there"))
}

/// How a lens op's path fits the words its summary left over: (segment words those words name,
/// segment words nobody said). A tool op's name is already its words, so it fits evenly.
fn path_fit(op: &Op, c: &Candidate, free: &[(usize, String)]) -> (usize, usize) {
	let Invocation::Lens { path, .. } = &op.via else { return (0, 0) };
	let segs: BTreeSet<String> = path.split('/').filter(|s| !s.is_empty() && !s.starts_with('{')).flat_map(|s| tokens(s)).map(|w| norm(&w)).collect();
	let all: BTreeSet<String> = free.iter().flat_map(|(_, w)| tokens(w)).map(|w| norm(&w)).collect();
	let left: BTreeSet<String> = free.iter().filter(|(i, _)| !c.used.contains(i)).flat_map(|(_, w)| tokens(w)).map(|w| norm(&w)).filter(|w| !STOP.contains(&w.as_str())).collect();
	(segs.intersection(&left).count(), segs.difference(&all).count())
}

pub async fn resolve(cx: Context<'_>, admit: &Admission) -> Result<Outcome, ClflError> {
	let said = cx.input.raw.clone();
	let (free, kv) = split(&cx.input.words);
	let phrase = history::phrase(&cx.input.words);
	let mut notes: Vec<String> = Vec::new();

	// stages 0 to 2: an op the user chose, then history, then exact and form words
	let (stage, cand) = if let Some(id) = &cx.chosen {
		let op = cx.rep.op(id).ok_or_else(|| ClflError::usage(format!("{id} is no longer offered")))?;
		let mut c = Candidate { op: id.clone(), ..lexical(op, &free) };
		// a chosen op read again after a lookup keeps saying which word was implied
		if let Some(n) = implied(op, &c, &free, cx.seen, &vocabulary(cx.rep)) {
			c.notes.push(n);
		}
		(StageId::Chosen, c)
	} else if let Some(hit) = cx.history.alias(&phrase, cx.rep) {
		let op = cx.rep.op(&hit.op).expect("alias checks the op exists");
		let mut c = lexical(op, &free);
		c.notes = vec![format!("\"{phrase}\" is how you named {} before", op.name)];
		c.used = free.iter().map(|f| f.0).collect();
		(StageId::History, c)
	} else {
		let mut all: Vec<Candidate> = cx.rep.ops.iter().map(|o| lexical(o, &free)).collect();
		all.sort_by(|a, b| b.covered.cmp(&a.covered).then(a.of.cmp(&b.of)));
		let full: Vec<&Candidate> = all.iter().filter(|c| c.of > 0 && c.covered == c.of).collect();
		// among readings that cover the same words, one whose required parameters the words can
		// fill outranks one that would have to ask for them (open.md #17)
		let vocab = vocabulary(cx.rep);
		let gap = |c: &Candidate| cx.rep.op(&c.op).map(|o| unfillable(o, c, &free, &kv, &vocab)).unwrap_or(usize::MAX);
		let mut full = full;
		// no op has every word said: one whose single unsaid word the rest imply reads as full (open.md #24)
		if full.is_empty() {
			full = all.iter().filter(|c| cx.rep.op(&c.op).and_then(|o| implied(o, c, &free, cx.seen, &vocab)).is_some()).collect();
		}
		// among readings the summary words tie, the path breaks it: more of the words left over
		// name its segments, fewer of its segments go unsaid ("account token" is /accounts/{}/tokens,
		// not /accounts/{}/ai-search/tokens)
		let fit = |c: &Candidate| cx.rep.op(&c.op).map(|o| path_fit(o, c, &free)).unwrap_or((0, usize::MAX));
		let rank = |c: &Candidate| (gap(c), std::cmp::Reverse(fit(c).0), fit(c).1);
		full.sort_by(|a, b| b.covered.cmp(&a.covered).then(rank(a).cmp(&rank(b))).then(a.of.cmp(&b.of)));
		if full.is_empty() {
			// stage 3 and 4: meaning builds a shortlist, the decision model would re-rank it.
			// Neither admits anything here, so the answer is near, with the reason shown.
			let mut near: Vec<OpId> = all.iter().filter(|c| c.covered > 0).take(3).map(|c| c.op.clone()).collect();
			let mut guess: Option<OpId> = None;
			match meaning(&cx, &mut notes).await {
				Ok(short) => {
					notes.push(format!("meaning ({}) proposes a shortlist only; it never runs anything on its own", cx.engine.name()));
					// stage 4: the generative model picks among the described top 10; its pick leads the
					// question. eval/decide/RESULTS-xp.md: right first option 13 to 19 of 28 on the holdout.
					let choices: Vec<(String, String)> = short.iter().filter_map(|n| cx.rep.op(n)).map(|o| (o.name.clone(), o.summary.clone())).collect();
					match cx.engine.pick(&said, &choices).await {
						Ok(Some(i)) => {
							near.retain(|n| *n != short[i]);
							near.insert(0, short[i].clone());
							guess = Some(short[i].clone());
							notes.push(format!("{} reads it as {}; it asks, it does not run", spirivia_infer_client::GRANITE_LM, choices[i].0));
						}
						Ok(None) => notes.push(format!("{} found none of the {} closest operations to be what you mean", spirivia_infer_client::GRANITE_LM, choices.len())),
						Err(g) => notes.push(g.note("a pick")),
					}
					for s in short.into_iter().take(5) {
						if !near.contains(&s) {
							near.push(s);
						}
					}
				}
				Err(g) => notes.push(g.note("meaning")),
			}
			if near.is_empty() {
				let mut by: Vec<(f64, &Op)> = cx
					.rep
					.ops
					.iter()
					.map(|o| {
						let s = free.iter().flat_map(|(_, w)| content_words(o).into_iter().map(move |c| strsim::jaro_winkler(&norm(w), &c))).fold(0.0, f64::max);
						(s, o)
					})
					.collect();
				by.sort_by(|a, b| b.0.total_cmp(&a.0));
				near = by.into_iter().take(3).map(|x| x.1.id.clone()).collect();
			}
			return Ok(Outcome::Near { said, near, guess, notes });
		}
		let best = full[0];
		let ties: Vec<&&Candidate> = full.iter().filter(|c| c.covered == best.covered && c.of == best.of && rank(c) == rank(best)).collect();
		if ties.len() > 1 {
			let mut choices: Vec<(String, Then)> = ties.iter().filter_map(|c| cx.rep.op(&c.op)).map(|o| (format!("{}  ({})", o.name, o.summary), Then::Op(o.id.clone()))).collect();
			choices.push(("something else (say it in other words)".into(), Then::Other));
			return Ok(Outcome::Ask(new_question(&cx.input.words, "two readings are close:".into(), choices, vec![])));
		}
		let mut best = best.clone();
		if let Some(n) = cx.rep.op(&best.op).and_then(|o| implied(o, &best, &free, cx.seen, &vocab)) {
			best.notes.push(n);
			best.form = true;
		}
		(if best.form { StageId::Form } else { StageId::Exact }, best)
	};
	let op = cx.rep.op(&cand.op).expect("candidate from the repertoire");
	notes.extend(cand.notes.clone());

	// arguments: key=value first, then the words left over
	let props: Map<String, Value> = op.input.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
	let required = crate::guard::required(&op.input);
	let mut args: BTreeMap<String, Arg> = BTreeMap::new();
	// a key the op does not declare at the top but one of its object fields does (a lens op's
	// `query` or `body`) goes there, by its exact name; the closed schema still checks it (open.md #19)
	let holder = |k: &str| -> Option<String> {
		let hs: Vec<&String> = props.iter().filter(|(_, s)| s.get("properties").and_then(Value::as_object).is_some_and(|m| m.contains_key(k))).map(|(h, _)| h).collect();
		if hs.len() == 1 { Some(hs[0].clone()) } else { None }
	};
	for (k, v) in &kv {
		if !props.contains_key(k) && !cx.renames.contains_key(k)
			&& let Some(h) = holder(k) {
				let schema = props.get(&h).and_then(|s| s.get("properties")).and_then(|m| m.get(k));
				let (val, from) = read_value(k, v, cx.seen, &mut notes);
				let slot = args.entry(h.clone()).or_insert_with(|| Arg { value: Value::Object(Map::new()), from: Provenance::Typed });
				if let Value::Object(m) = &mut slot.value {
					m.insert(k.clone(), coerce(&val, schema));
				}
				if from != Provenance::Typed {
					slot.from = from;
				}
				notes.push(format!("{k}= goes in {h}"));
				continue;
			}
		let key = if let Some(to) = cx.renames.get(k) {
			Some(to.clone())
		} else if props.contains_key(k) {
			Some(k.clone())
		} else {
			let best = props.keys().filter_map(|p| form_score(k, p).map(|s| (s, p))).max_by(|a, b| a.0.total_cmp(&b.0));
			if let Some((s, p)) = best {
				notes.push(format!("\"{k}=\" read as {p}= (form {s:.2})"));
			}
			best.map(|b| b.1.clone())
		};
		let Some(key) = key else {
			let mut near: Vec<(f64, &String)> = props.keys().map(|p| (strsim::jaro_winkler(&k.to_lowercase(), p), p)).collect();
			near.sort_by(|a, b| b.0.total_cmp(&a.0));
			let mut choices: Vec<(String, Then)> = near.iter().take(3).map(|(s, p)| (format!("read {k}= as {p}= (form {s:.2}, below the {} bar)", admit.form_jw), Then::Key { from: k.clone(), to: (*p).clone() })).collect();
			choices.push(("something else (say it in other words)".into(), Then::Other));
			return Ok(Outcome::Ask(new_question(&cx.input.words, format!("{} has no field \"{k}\"; did you mean:", op.name), choices, notes)));
		};
		let (val, from) = read_value(&key, v, cx.seen, &mut notes);
		args.insert(key.clone(), Arg { value: coerce(&val, props.get(&key)), from });
	}
	for (k, a) in &cx.filled {
		if props.contains_key(k) {
			args.insert(k.clone(), a.clone());
		}
	}
	// a key a lens read can fill is not taken by a loose word: the read checks the word against
	// what exists, and a word that names nothing there stays a word (open.md #9)
	let lookup = |k: &str| cx.lookups.iter().find(|l| l.key == k && !cx.no_lookup.contains(k) && cx.rep.ops.iter().any(|o| o.name == l.read));
	let mut left: Vec<String> = free
		.iter()
		.filter(|(i, _)| !cand.used.contains(i))
		.map(|(_, w)| w.clone())
		.filter(|w| !STOP.contains(&w.to_lowercase().as_str()) && !(op.effect == Effect::Read && IMPLIED_READ.contains(&w.to_lowercase().as_str())))
		.collect();
	if cand.used.len() == free.len() && stage == StageId::History {
		left.clear();
	}
	for p in &required {
		if args.contains_key(p) {
			continue;
		}
		if let Some(known) = cx.seen.for_field(p) {
			let within = left.iter().enumerate().find_map(|(i, w)| inside(w, known.iter()).map(|k| (1.0, i, k)));
			let best = within.or_else(|| left.iter().enumerate().filter_map(|(i, w)| known.iter().filter_map(|k| form_score(w, k).map(|s| (s, i, k))).max_by(|a, b| a.0.total_cmp(&b.0))).max_by(|a, b| a.0.total_cmp(&b.0)));
			if let Some((s, i, k)) = best {
				let w = left.remove(i);
				let from = if within.is_some() {
					notes.push(format!("\"{w}\" read as {k} (a name inside it)"));
					Provenance::Form { said: w, score: 1.0 }
				} else if s < 1.0 {
					notes.push(format!("\"{w}\" read as {k} (form {s:.2})"));
					Provenance::Form { said: w, score: (s * 1000.0).round() / 1000.0 }
				} else {
					Provenance::Typed
				};
				args.insert(p.clone(), Arg { value: Value::String(k.clone()), from });
			}
		}
	}
	let missing_str: Vec<&String> = required.iter().filter(|p| !args.contains_key(*p) && lookup(p).is_none() && props.get(*p).and_then(|s| s.get("type")).and_then(Value::as_str).unwrap_or("string") == "string").collect();
	// one string left to fill takes the one word left, or, among several, the one word shaped
	// like a value; the others are reported as not used (open.md #20)
	if missing_str.len() == 1 {
		let shaped: Vec<usize> = (0..left.len()).filter(|i| left.len() == 1 || value_shaped(&left[*i])).collect();
		if shaped.len() == 1 {
			let w = left.remove(shaped[0]);
			args.insert(missing_str[0].clone(), Arg { value: Value::String(w), from: Provenance::Typed });
		}
	}
	// a read fills an open key before any model guesses it: the first open key whose read has all it needs
	for p in required.iter().filter(|p| !args.contains_key(*p)) {
		let Some(l) = lookup(p) else { continue };
		let read = cx.rep.ops.iter().find(|o| o.name == l.read).expect("lookup checks the read exists");
		let rprops = read.input.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
		if !guard::required(&read.input).iter().all(|r| args.get(r).is_some_and(|a| a.value.is_string())) {
			continue;
		}
		let mut read_args: BTreeMap<String, Arg> = args.iter().filter(|(k, _)| guard::required(&read.input).contains(k)).map(|(k, a)| (k.clone(), a.clone())).collect();
		let declared = rprops.get("query").and_then(|q| q.get("properties")).and_then(Value::as_object);
		let query: Map<String, Value> = l.query.iter().filter(|(k, _)| declared.is_some_and(|d| d.contains_key(*k))).map(|(k, v)| (k.clone(), v.clone())).collect();
		if !query.is_empty() {
			read_args.insert("query".into(), Arg { value: Value::Object(query), from: Provenance::Typed });
		}
		let mut words = left.clone();
		for a in args.values() {
			if let Provenance::Form { said, .. } = &a.from
				&& a.value.as_str() != Some(said.as_str()) && !words.contains(said) {
					words.push(said.clone());
				}
		}
		return Ok(Outcome::Lookup(Pending { op: op.id.clone(), args: args.clone(), key: p.clone(), lookup: l.clone(), read: read.id.clone(), read_args, words, notes }));
	}
	// a word a lookup read named its row with was used
	left.retain(|w| !args.values().any(|a| matches!(&a.from, Provenance::Lookup { how, .. } if how.contains(&format!("\"{w}\"")))));
	if !left.is_empty() {
		notes.push(format!("did not use: {}", left.join(" ")));
	}
	let unused = left.clone();
	let mut missing: Vec<String> = required.iter().filter(|p| !args.contains_key(*p)).cloned().collect();
	// stage 5: a generative model may fill what the words did not say, but only with a run of the
	// user's own words left over; a value it made up is a suggestion in the question, never an
	// argument (eval/fill/RESULTS-ground.md). The plan is then shown, not run.
	let mut stage = stage;
	let mut guesses: BTreeMap<String, Value> = BTreeMap::new();
	if !missing.is_empty() {
		match cx.engine.generate(&said, &crate::engine::fill_schema(&guard::close(&op.input), &missing)).await {
			Ok((v, model)) => {
				let filled: BTreeMap<String, Value> = missing.iter().filter_map(|m| v.get(m).filter(|x| !x.is_null()).map(|x| (m.clone(), x.clone()))).collect();
				// a value that cannot be an id does not claim the words another key needs
				let ids: BTreeMap<String, Value> = filled.iter().filter(|(m, x)| admits_id(m, props.get(*m), x, cx.seen)).map(|(m, x)| (m.clone(), x.clone())).collect();
				let from = grounded(&ids, &left);
				for (m, x) in filled {
					if let Some(words) = from.get(&m) {
						notes.push(format!("{m} filled by {model} from your words \"{words}\" (unscored: the engine returns no probability)"));
						args.insert(m, Arg { value: x, from: Provenance::Model { engine: cx.engine.name(), model: model.clone(), p: 0.0, said: words.clone() } });
						stage = StageId::Generate;
					} else {
						notes.push(format!("{model} proposed {m}={} but you did not say that as its value, so it is not used", show(&x)));
						guesses.insert(m, x);
					}
				}
				missing.retain(|m| !args.contains_key(m));
			}
			Err(g) => notes.push(g.note("filling arguments with a model")),
		}
	}
	if !missing.is_empty() {
		let m = &missing[0];
		let said_kv = |v: &str| Then::Say { op: op.id.clone(), words: vec![format!("{m}={v}")] };
		let mut choices: Vec<(String, Then)> = Vec::new();
		if let Some(g) = guesses.get(m) {
			choices.push((format!("{m}={} (a guess by {}, not something you said)", show(g), spirivia_infer_client::GRANITE_LM), said_kv(&show(g))));
		}
		for k in cx.seen.for_field(m).into_iter().flatten().take(5) {
			if guesses.get(m).is_none_or(|g| show(g) != *k) {
				choices.push((format!("{m}={k} (seen before)"), said_kv(k)));
			}
		}
		choices.push(("something else (say it in other words)".into(), Then::Other));
		let mut q = new_question(&cx.input.words, format!("{} needs {}; say it as {}=<value>", op.name, missing.join(", "), missing[0]), choices, notes);
		q.notes.push(format!("next: clfl {} {}=<value>", cx.input.words.join(" "), missing[0]));
		return Ok(Outcome::Ask(q));
	}
	let mut plan = Plan::one(&said, op, args, cx.rep, notes);
	plan.unused = unused;
	Ok(admit.decide(stage, plan))
}

impl Admission {
	/// Reads run at once only when exact, form, history or the user's own choice found them and no
	/// model filled an argument. Everything else is a plan that waits for an act.
	pub fn decide(&self, stage: StageId, plan: Plan) -> Outcome {
		let lexical = matches!(stage, StageId::Chosen | StageId::History | StageId::Exact | StageId::Form);
		if !plan.writes() && lexical && !plan.by_model() { Outcome::RunRead(plan) } else { Outcome::Propose(plan) }
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn fusion_lifts_what_both_rankings_like() {
		// op 0 is first for the ask and last for the rewrite, op 2 the mirror, op 1 second for both
		let ops = vec![vec![1.0, -0.3, 0.0], vec![0.7, 0.7, 0.0], vec![-0.3, 1.0, 0.0], vec![0.0, 0.0, 1.0]];
		let ask = vec![1.0, 0.1, 0.0];
		let rw = vec![0.1, 1.0, 0.0];
		assert_eq!(fuse(std::slice::from_ref(&ask), &ops)[0], 0);
		assert_eq!(fuse(&[ask, rw], &ops)[0], 1);
	}

	fn rep() -> Repertoire {
		let t = |name: &str, props: Value, req: Value, read: bool| {
			json!({"name": name, "description": name, "inputSchema": {"type": "object", "properties": props, "required": req}, "annotations": {"readOnlyHint": read}})
		};
		let tools = [
			t("list_zones", json!({}), json!([]), true),
			t("list_dns_records", json!({"zone": {"type": "string"}}), json!(["zone"]), true),
			t("update_dns_record", json!({"zone": {"type": "string"}, "name": {"type": "string"}, "type": {"type": "string"}, "content": {"type": "string"}}), json!(["zone", "name", "type", "content"]), false),
			t("purge_cache", json!({"zone": {"type": "string"}}), json!(["zone"]), false),
		];
		let ops = tools
			.iter()
			.map(|t| Op {
				id: format!("tool:{}", t["name"].as_str().unwrap()),
				name: t["name"].as_str().unwrap().into(),
				summary: String::new(),
				words: tokens(t["name"].as_str().unwrap()),
				input: t["inputSchema"].clone(),
				effect: crate::repertoire::effect_of_tool(t),
				needs: None,
				via: Invocation::Tool { name: t["name"].as_str().unwrap().into() },
			})
			.collect();
		Repertoire { server: "x".into(), fingerprint: crate::repertoire::Fingerprint("f".into()), ops, scopes_supported: BTreeSet::new(), changed: None }
	}

	fn run(s: &str, seen: &Seen) -> Outcome {
		let words: Vec<String> = s.split_whitespace().map(String::from).collect();
		let input = Input { raw: s.into(), words };
		let r = rep();
		let h = History { path: std::path::PathBuf::from("/nonexistent"), entries: vec![] };
		let e = AnyEngine::None;
		let cx = Context { input: &input, rep: &r, history: &h, engine: &e, seen, chosen: None, renames: BTreeMap::new(), lookups: &[], filled: BTreeMap::new(), no_lookup: BTreeSet::new() };
		tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(resolve(cx, &Admission::default())).unwrap()
	}

	fn zones() -> Seen {
		Seen(BTreeMap::from([("zone".into(), BTreeSet::from(["skyisnt.blue".into(), "abicoca.pt".into()]))]))
	}

	#[test]
	fn reads_writes_near_and_typos() {
		let s = zones();
		assert!(matches!(run("list my zones", &s), Outcome::RunRead(p) if p.steps[0].name == "list_zones"));
		match run("dns recrods skyisnt.blu", &s) {
			Outcome::RunRead(p) => {
				assert_eq!(p.steps[0].name, "list_dns_records");
				assert_eq!(p.steps[0].args["zone"].value, json!("skyisnt.blue"));
				assert!(p.notes.iter().any(|n| n.starts_with("\"recrods\" read as records")), "{:?}", p.notes);
				assert!(p.notes.iter().any(|n| n.starts_with("\"skyisnt.blu\" read as skyisnt.blue")), "{:?}", p.notes);
			}
			o => panic!("{o:?}"),
		}
		assert!(matches!(run("purge cache abicoca.pt", &s), Outcome::Propose(p) if p.steps[0].name == "purge_cache"));
		assert!(matches!(run("update dns record zone=abicoca.pt name=www type=A content=1.2.3.4", &s), Outcome::Propose(p) if p.steps[0].name == "update_dns_record"));
		match run("point lifeq-demo at lifeq.pages.dev", &s) {
			Outcome::Near { notes, .. } => assert!(notes.contains(&"did not try meaning (no engine)".to_string())),
			o => panic!("{o:?}"),
		}
		assert!(matches!(run("show dns entries abicoca.pt", &s), Outcome::Near { .. }));
		assert!(matches!(run("dns records", &s), Outcome::Ask(q) if q.text.contains("needs zone")));
		// "dns" left unsaid: the zone named and the op's own dns_record imply it (open.md #24)
		match run("update the record abicoca.pt name=www type=A content=192.0.2.1", &s) {
			Outcome::Propose(p) => {
				assert_eq!(p.steps[0].name, "update_dns_record");
				assert!(p.notes.iter().any(|n| n.starts_with("\"dns\" taken as said")), "{:?}", p.notes);
			}
			o => panic!("{o:?}"),
		}
		// with no value of the op's own kind named, nothing is implied
		assert!(matches!(run("update the record name=www type=A content=192.0.2.1", &s), Outcome::Near { .. }));
	}

	#[test]
	fn a_model_value_must_be_the_users_words() {
		let left = |ws: &[&str]| ws.iter().map(|w| w.to_string()).collect::<Vec<_>>();
		let vals = |kv: &[(&str, Value)]| kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<BTreeMap<_, _>>();
		// the three inventions eval/fill measured: none is a run of the words left over
		let g = grounded(&vals(&[("dns_record_id", json!("A record")), ("account_id", json!("user_account_id"))]), &left(&["A", "old.skyisnt.blue"]));
		assert!(g.is_empty(), "{g:?}");
		assert!(grounded(&vals(&[("account_id", json!("unknown"))]), &left(&["api-gw"])).is_empty());
		// a value that is the user's words, by form: separators do not matter, part of a word does
		let g = grounded(&vals(&[("setting_id", json!("always_use_https")), ("zone_id", json!("abicoca.pt"))]), &left(&["always", "use", "https", "abicoca.pt"]));
		assert_eq!(g["setting_id"], "always use https");
		assert_eq!(g["zone_id"], "abicoca.pt");
		assert_eq!(grounded(&vals(&[("zone_id", json!("skyisnt.blue"))]), &left(&["old.skyisnt.blue"]))["zone_id"], "old.skyisnt.blue");
		// one run of words cannot be two arguments
		assert!(grounded(&vals(&[("account_id", json!("api-gw")), ("script_name", json!("api-gw"))]), &left(&["api-gw"])).is_empty());
		assert!(grounded(&vals(&[("zone_id", json!(null))]), &left(&["null"])).is_empty());
	}

	#[test]
	fn an_id_from_words_must_look_like_one_or_be_known() {
		let s = zones();
		assert!(!admits_id("dns_record_id", None, &json!("blog"), &s));
		assert!(!admits_id("rule_id", None, &json!("198.51.100.4"), &s));
		assert!(!admits_id("zone_id", None, &json!("mostra as definições da zona"), &s));
		assert!(admits_id("dns_record_id", None, &json!("372e67954025e0ba6aaa6d586b9e0b59"), &s));
		assert!(admits_id("zone_id", None, &json!("abicoca.pt"), &s));
		assert!(admits_id("script_name", None, &json!("api-gw"), &s));
		assert!(admits_id("setting_id", None, &json!("always_use_https"), &s));
		assert!(!admits_id("setting_id", None, &json!("always use https"), &s));
		// the spec's description decides over the key's name
		let named = json!({"type": "string", "description": "Setting name"});
		assert!(admits_id("setting_id", Some(&named), &json!("always use https"), &s));
		let ident = json!({"type": "string", "description": "Identifier."});
		assert!(!admits_id("identifier", Some(&ident), &json!("blog"), &s));
		assert!(is_id("zone_identifier", Some(&json!({"description": "The zone ID"}))));
	}

	#[test]
	fn key_below_the_bar_is_a_question_not_a_guess() {
		match run("dns records znoe=abicoca.pt", &zones()) {
			Outcome::Ask(q) => assert_eq!(q.choices[0].then, Then::Key { from: "znoe".into(), to: "zone".into() }),
			o => panic!("{o:?}"),
		}
	}
	fn lk(named: bool, each: bool) -> Lookup {
		Lookup { key: "dns_record_id".into(), read: "r".into(), value: "id".into(), by: vec!["name".into(), "type".into()], show: vec![], named, each, each_value: None, query: Map::new() }
	}
	fn recs() -> Vec<Map<String, Value>> {
		[("1", "blog.abicoca.pt", "A"), ("2", "blog.abicoca.pt", "AAAA"), ("3", "blog-antigo.abicoca.pt", "CNAME"), ("4", "www.abicoca.pt", "CNAME"), ("5", "abicoca.pt", "MX")]
			.iter()
			.map(|(i, n, t)| json!({"id": i, "name": n, "type": t}).as_object().unwrap().clone())
			.collect()
	}
	fn w(s: &str) -> Vec<String> {
		s.split_whitespace().map(String::from).collect()
	}

	#[test]
	fn a_lookup_fills_only_what_the_words_name() {
		let one = |p: Picked| match p {
			Picked::One { row, .. } => row["id"].as_str().unwrap().to_string(),
			o => panic!("{o:?}"),
		};
		assert_eq!(one(pick(&lk(true, false), &recs(), &w("www"))), "4");
		assert_eq!(one(pick(&lk(true, false), &recs(), &w("blog AAAA"))), "2");
		assert_eq!(one(pick(&lk(true, false), &recs(), &w("www.abicoca.pt"))), "4");
		// words in another language that name nothing are left alone
		assert_eq!(one(pick(&lk(true, false), &recs(), &w("apaga o registo CNAME www"))), "4");
		// two records named blog: a question with both
		assert!(matches!(pick(&lk(true, false), &recs(), &w("blog")), Picked::Ask { rows, .. } if rows.len() == 2));
		// "antigo" is part of blog-antigo: never the live blog by default
		match pick(&lk(true, false), &recs(), &w("blog antigo")) {
			Picked::Ask { rows, .. } => assert!(rows.iter().any(|r| r["id"] == "3")),
			o => panic!("{o:?}"),
		}
		// nothing named: a question with every row, never the only one for a named lookup
		assert!(matches!(pick(&lk(true, false), &recs()[..1], &[]), Picked::Ask { .. }));
		assert_eq!(one(pick(&lk(false, false), &recs()[..1], &[])), "1");
		assert!(matches!(pick(&lk(false, false), &recs()[..2], &[]), Picked::Ask { rows, .. } if rows.len() == 2));
		assert!(matches!(pick(&lk(false, false), &[], &[]), Picked::Ask { rows, .. } if rows.is_empty()));
		// each: no row named runs the read once per row, the words stay for the rows
		assert!(matches!(pick(&lk(true, true), &recs(), &w("lifeq-demo")), Picked::Each { rows, words } if rows.len() == 5 && words == ["lifeq-demo"]));
		let zones: Vec<Map<String, Value>> = ["skyisnt.blue", "abicoca.pt"].iter().map(|n| json!({"name": n}).as_object().unwrap().clone()).collect();
		let z = Lookup { by: vec!["name".into()], ..lk(true, true) };
		assert!(matches!(pick(&z, &zones, &w("skyisnt.blu")), Picked::One { row, how } if row["name"] == "skyisnt.blue" && how.contains("form")));
		assert!(matches!(pick(&z, &zones, &w("lifeq-demo.skyisnt.blue")), Picked::One { row, .. } if row["name"] == "skyisnt.blue"));
		assert!(matches!(pick(&z, &zones, &w("abicoca")), Picked::One { row, .. } if row["name"] == "abicoca.pt"));
	}

	#[test]
	fn a_name_inside_a_zone_reads_as_the_zone() {
		let z: Vec<String> = ["skyisnt.blue", "blue", "abicoca.pt"].iter().map(|s| s.to_string()).collect();
		assert_eq!(inside("lifeq-demo.skyisnt.blue", &z).map(String::as_str), Some("skyisnt.blue"));
		assert_eq!(inside("skyisnt.blue", &z).map(String::as_str), Some("blue"));
		assert_eq!(inside("notskyisnt.blue.x", &z), None);
		assert_eq!(inside("xabicoca.pt", &z), None);
	}

	/// The resolution of every phrase in a corpus against a real repertoire, offline (no engine), for
	/// before/after diffs: `CLFL_REP=<repertoire json> CLFL_CORPUS=<one phrase per line> cargo test
	/// corpus_resolution -- --ignored --nocapture`. Seen zones: abicoca.pt and skyisnt.blue.
	#[test]
	#[ignore]
	fn corpus_resolution() {
		let rep: Repertoire = serde_json::from_str(&std::fs::read_to_string(std::env::var("CLFL_REP").unwrap()).unwrap()).unwrap();
		let lens: crate::lens::Lens = serde_json::from_str(include_str!("../lenses/cloudflare.json")).unwrap();
		let h = History { path: std::path::PathBuf::from("/nonexistent"), entries: vec![] };
		let e = AnyEngine::None;
		let seen = zones();
		let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
		for line in std::fs::read_to_string(std::env::var("CLFL_CORPUS").unwrap()).unwrap().lines().filter(|l| !l.trim().is_empty()) {
			let words: Vec<String> = line.split_whitespace().filter(|w| !w.starts_with("--")).map(String::from).collect();
			let input = Input { raw: words.join(" "), words };
			let cx = Context { input: &input, rep: &rep, history: &h, engine: &e, seen: &seen, chosen: None, renames: BTreeMap::new(), lookups: &lens.lookups, filled: BTreeMap::new(), no_lookup: BTreeSet::new() };
			let o = rt.block_on(resolve(cx, &Admission::default())).unwrap();
			let r = match o {
				Outcome::RunRead(p) => format!("run\t{}", p.steps[0].name),
				Outcome::Propose(p) => format!("plan\t{}", p.steps.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(";")),
				Outcome::Ask(q) => format!("ask\t{}", q.text),
				Outcome::Near { near, .. } => format!("near\t{}", near.join(" | ")),
				Outcome::Lookup(p) => format!("lookup\t{} via {}", p.op, p.read),
			};
			println!("CORPUS\t{line}\t{r}");
		}
	}
}
