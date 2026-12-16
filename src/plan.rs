//! A plan is data: the steps, every argument with where it came from, the state, the undo.

use crate::error::{ClflError, Code};
use crate::repertoire::{Effect, Fingerprint, Op, OpId, Repertoire};
use crate::runner::Observation;
use crate::store::{self, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub type PlanId = String;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "from", rename_all = "lowercase")]
pub enum Provenance {
	/// The user typed it as is.
	Typed,
	/// The user typed something close, read by form evidence.
	Form { said: String, score: f64 },
	History { entry: u64 },
	/// Taken from the prior state that step `step` of the proposal read.
	Read { step: usize },
	/// Found by a lens lookup read (`read`), in the row the user's words named (`how`).
	Lookup { read: String, how: String },
	/// Built by the lens shape of the op from the user's words (`said`); the rows it picks by them
	/// are added at run time and noted.
	Shape { said: String },
	/// A model wrote it, and `said` is the run of the user's own words it came from: a model value
	/// that is not in the words never reaches a plan (eval/fill/RESULTS-ground.md).
	Model {
		engine: String,
		model: String,
		p: f32,
		#[serde(default)]
		said: String,
	},
}

impl Provenance {
	pub fn by_model(&self) -> bool {
		matches!(self, Provenance::Model { .. })
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Arg {
	pub value: Value,
	#[serde(flatten)]
	pub from: Provenance,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
	pub op: OpId,
	/// The op's name when the plan was made, for messages after the op is gone.
	pub name: String,
	pub args: BTreeMap<String, Arg>,
	pub effect: Effect,
}

impl Step {
	pub fn args_json(&self) -> Value {
		Value::Object(self.args.iter().map(|(k, a)| (k.clone(), a.value.clone())).collect::<Map<_, _>>())
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum PlanState {
	Proposed,
	Checked,
	Confirmed,
	Running { done: usize },
	Done,
	Refused { why: Observation },
	Partial { done: usize, why: Observation },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
	pub at: u64,
	pub event: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
	pub id: PlanId,
	pub said: String,
	/// How clfl read the words, in its words.
	pub reading: String,
	pub steps: Vec<Step>,
	#[serde(flatten)]
	pub state: PlanState,
	pub undo: Option<Box<Plan>>,
	/// Why there is no undo, when there is none.
	pub undo_note: Option<String>,
	pub repertoire: Fingerprint,
	pub notes: Vec<String>,
	#[serde(default)]
	pub log: Vec<LogEntry>,
	/// The user's words the reading did not take; a lens shape may build a body from them.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub unused: Vec<String>,
	/// A part of the body still to be picked from a read by these words, at run time, because the
	/// read needs the same scope as the write (a lens shape's `pick`). Bound by the digest.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub fill: Option<Fill>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fill {
	/// The words the rows are picked by.
	pub words: Vec<String>,
	/// JSON pointer into the step's arguments where the picked rows go (`/body/policies/0/permission_groups`).
	pub at: String,
	/// Scopes the read turned out to need when it was tried on the login: they join the click.
	#[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
	pub needs: std::collections::BTreeSet<String>,
}

pub fn new_id() -> PlanId {
	format!("p{}", store::random_hex(2))
}

/// `name {"k": "v"}`, the one-line reading of a step.
pub fn step_line(s: &Step) -> String {
	if s.args.is_empty() { s.name.clone() } else { format!("{} {}", s.name, crate::render::pyjson(&s.args_json())) }
}

impl Plan {
	pub fn one(said: &str, op: &Op, args: BTreeMap<String, Arg>, rep: &Repertoire, notes: Vec<String>) -> Plan {
		let step = Step { op: op.id.clone(), name: op.name.clone(), args, effect: op.effect };
		Plan {
			id: new_id(),
			said: said.into(),
			reading: step_line(&step),
			steps: vec![step],
			state: PlanState::Proposed,
			undo: None,
			undo_note: None,
			repertoire: rep.fingerprint.clone(),
			notes,
			log: Vec::new(),
			unused: Vec::new(),
			fill: None,
		}
	}
	pub fn writes(&self) -> bool {
		self.steps.iter().any(|s| s.effect.writes())
	}
	/// sha256 over (op, args) of every step: what a plan grant's click is bound to.
	pub fn digest(&self) -> String {
		use sha2::{Digest, Sha256};
		let v: Vec<(String, Value)> = self.steps.iter().map(|s| (s.op.clone(), s.args_json())).collect();
		// a pick still to come is part of what the click is for; a plan without one digests as before
		let bytes = match &self.fill {
			None => serde_json::to_vec(&v),
			Some(f) => serde_json::to_vec(&(v, f)),
		};
		store::hex(&Sha256::digest(bytes.expect("json")))
	}
	pub fn by_model(&self) -> bool {
		self.steps.iter().any(|s| s.args.values().any(|a| a.from.by_model()))
	}
	pub fn event(&mut self, e: impl Into<String>) {
		self.log.push(LogEntry { at: crate::auth::now(), event: e.into() });
	}
	fn path(st: &Store, id: &str) -> std::path::PathBuf {
		st.state.join("plans").join(format!("{id}.json"))
	}
	pub fn save(&self, st: &Store) -> Result<(), ClflError> {
		store::write_json(&Self::path(st, &self.id), self)
	}
	pub fn load(st: &Store, id: &str) -> Result<Plan, ClflError> {
		if !id.chars().all(|c| c.is_ascii_alphanumeric()) {
			return Err(ClflError::usage(format!("{id} is not a plan id")));
		}
		store::read_json(&Self::path(st, id)).ok_or_else(|| ClflError::new(Code::Usage, "no_plan", format!("there is no plan {id}")).next("say what you want done; clfl makes a plan"))
	}
}

/// The read whose rows are the prior state of a write: a read op whose words are all among the
/// write's words, and whose required arguments the write already has. Structure only, no names.
pub fn related_read<'a>(write: &Op, args: &BTreeMap<String, Arg>, rep: &'a Repertoire) -> Option<&'a Op> {
	let content = |o: &Op| crate::resolve::content_words(o);
	let wc = content(write);
	rep.ops
		.iter()
		.filter(|o| o.effect == crate::repertoire::Effect::Read && matches!(o.via, crate::repertoire::Invocation::Tool { .. }) == matches!(write.via, crate::repertoire::Invocation::Tool { .. }))
		.filter(|o| {
			let rc = content(o);
			!rc.is_empty() && rc.len() < wc.len() && rc.iter().all(|w| wc.contains(w))
		})
		.filter(|o| crate::guard::required(&o.input).iter().all(|r| args.contains_key(r)))
		.max_by_key(|o| content(o).len())
}

/// A row's identity value names what the plan's value names: the same, or the plan's short name
/// under a domain the step also names (`lifeq-demo` in zone `skyisnt.blue` is
/// `lifeq-demo.skyisnt.blue`, as the server stores it).
fn same_thing(row: Option<&Value>, planned: &Value, step: &Step) -> bool {
	let Some(row) = row else { return false };
	if row == planned {
		return true;
	}
	let (Some(r), Some(p)) = (row.as_str(), planned.as_str()) else { return false };
	let (r, p) = (r.to_lowercase(), p.trim_end_matches('.').to_lowercase());
	r == p || step.args.values().filter_map(|a| a.value.as_str()).filter(|z| z.contains('.')).any(|z| r == format!("{p}.{}", z.trim_end_matches('.').to_lowercase()))
}

/// The undo of a write, from the rows the related read returned. A row matches on the identity
/// fields the write names (`id` or `name`); the undo puts its old values back.
pub fn derive_undo(plan: &Plan, write: &Op, read_step_value: &Value, rep: &Repertoire) -> Result<Plan, String> {
	let step = &plan.steps[0];
	let rows = crate::resolve::rows(read_step_value);
	let props = write.input.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
	let ident: Vec<&str> = ["id", "name"].into_iter().filter(|k| step.args.contains_key(*k)).collect();
	if ident.is_empty() {
		return Err("the write names no id or name to find its prior state by".into());
	}
	let row = rows
		.iter()
		.find(|r| ident.iter().all(|k| step.args.get(*k).is_some_and(|a| same_thing(r.get(*k), &a.value, step))))
		.ok_or_else(|| format!("nothing with that {} existed before, and the server offers no inverse clfl can name", ident.join(" and ")))?;
	let mut args = BTreeMap::new();
	for (k, a) in &step.args {
		let v = row.get(k).filter(|_| props.contains_key(k)).cloned();
		args.insert(k.clone(), match v {
			Some(v) => Arg { value: v, from: Provenance::Read { step: 0 } },
			None => a.clone(),
		});
	}
	if args.iter().filter(|(k, _)| !ident.contains(&k.as_str())).all(|(k, a)| step.args.get(k).map(|b| &b.value) == Some(&a.value)) {
		return Err("the prior state already equals the plan; nothing would change".into());
	}
	let mut u = Plan::one(&format!("undo {}", plan.id), write, args, rep, vec![format!("prior state read before {} was proposed", plan.id)]);
	u.id = format!("{}u", plan.id);
	Ok(u)
}
