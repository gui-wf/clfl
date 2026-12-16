//! Runs a checked plan. The only module that sends `tools/call` for a plan.

use crate::error::{ClflError, Code};
use crate::guard::{self, Checked};
use crate::lens::{self, Lens};
use crate::mcp::McpClient;
use crate::plan::{Plan, PlanState};
use crate::repertoire::{Invocation, Repertoire};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "observed", rename_all = "snake_case")]
pub enum Observation {
	Ok { step: usize, value: Value },
	MissingScope { step: usize, scope: String, group: Option<String> },
	NoOauthScope { step: usize },
	InvalidField { step: usize, field: String, msg: String },
	UnknownPath { step: usize },
	/// A refusal that lists the names the server does know (open.md #18).
	KnownNames { step: usize, kind: String, names: Vec<String>, raw: String },
	Other { step: usize, raw: String },
}

impl Observation {
	pub fn ok(&self) -> bool {
		matches!(self, Observation::Ok { .. })
	}
	/// What the server said, in words a person reads.
	pub fn text(&self) -> String {
		match self {
			Observation::Ok { .. } => "it answered".into(),
			Observation::MissingScope { scope, .. } => format!("it needs {scope}"),
			Observation::NoOauthScope { .. } => "the server says no OAuth scope covers it, so no login can read it".into(),
			Observation::InvalidField { field, msg, .. } => format!("the server refused field {field}: {msg}"),
			Observation::UnknownPath { .. } => "the server does not know that path".into(),
			Observation::KnownNames { raw, .. } | Observation::Other { raw, .. } => format!("the server said: {raw}"),
		}
	}
}

/// The tool name and arguments one step sends.
pub fn wire(rep: &Repertoire, lens: Option<&Lens>, op_id: &str, args: &Value) -> Result<(String, Value), ClflError> {
	let op = rep.op(op_id).ok_or_else(|| ClflError::new(Code::Usage, "stale_plan", format!("operation {op_id} is gone")))?;
	match &op.via {
		Invocation::Tool { name } => Ok((name.clone(), args.clone())),
		Invocation::Lens { tool, method, path, .. } => {
			let t = lens.and_then(|l| l.invoke.as_ref()).ok_or_else(|| ClflError::new(Code::Usage, "no_lens", "this operation needs its lens, which is not loaded"))?;
			let path = guard::fill_path(path, args).map_err(|p| ClflError::new(Code::Usage, "path_refused", p.text()))?;
			let call = json!({"method": method, "path": path, "query": args.get("query"), "body": args.get("body")});
			let mut a = t.args.clone();
			a.insert(t.arg.clone(), json!(lens::render(t, &call)));
			Ok((tool.clone(), Value::Object(a)))
		}
	}
}

/// Run one-step read plans side by side, at most `width` in flight, each on its own fork of `mcp`.
/// Returns each plan with what its step observed, in the order given. Plans are not saved: they are
/// the parts of one read (a read across every zone).
pub async fn run_each(ps: Vec<Checked>, mcp: &McpClient, rep: &Repertoire, lens: Option<&Lens>, width: usize) -> Result<Vec<(Plan, Observation)>, ClflError> {
	let mut plans: Vec<Plan> = ps.into_iter().map(Checked::into_plan).collect();
	let mut calls = Vec::new();
	for p in &plans {
		if p.writes() || p.steps.len() != 1 {
			return Err(ClflError::usage("only one-step reads run side by side"));
		}
		calls.push(wire(rep, lens, &p.steps[0].op, &p.steps[0].args_json())?);
	}
	let mut outs: Vec<Option<Result<crate::mcp::ToolOut, ClflError>>> = (0..plans.len()).map(|_| None).collect();
	let mut set = tokio::task::JoinSet::new();
	let mut next = 0;
	loop {
		while set.len() < width.max(1) && next < calls.len() {
			let (tool, args) = calls[next].clone();
			let mut c = mcp.fork(next as u64 + 1);
			let i = next;
			set.spawn(async move { (i, c.call_tool(&tool, &args).await.map_err(crate::mcp::mcp_err)) });
			next += 1;
		}
		let Some(done) = set.join_next().await else { break };
		let (i, r) = done.map_err(|e| ClflError::new(Code::Network, "task", format!("a read did not finish: {e}")))?;
		outs[i] = Some(r);
	}
	let mut res = Vec::new();
	for (i, p) in plans.iter_mut().enumerate() {
		let o = match outs[i].take().expect("every call ran") {
			Ok(out) => lens::read_refusal(lens, &out, 0),
			Err(e) => Observation::Other { step: 0, raw: e.message },
		};
		p.state = if o.ok() { PlanState::Done } else { PlanState::Refused { why: o.clone() } };
		res.push((p.clone(), o));
	}
	Ok(res)
}

/// Run every step in order; stop at the first that is not Ok. The plan's state and log are
/// updated and saved after each step, so an interrupted run says how far it got.
pub async fn run(p: Checked, mcp: &mut McpClient, rep: &Repertoire, lens: Option<&Lens>, log: &Store) -> Result<(Plan, Vec<Observation>), ClflError> {
	let mut plan = p.into_plan();
	plan.state = PlanState::Confirmed;
	let mut obs = Vec::new();
	for i in 0..plan.steps.len() {
		plan.state = PlanState::Running { done: i };
		plan.save(log)?;
		let (tool, args) = wire(rep, lens, &plan.steps[i].op, &plan.steps[i].args_json())?;
		plan.event(format!("call {tool} (step {i})"));
		let out = mcp.call_tool(&tool, &args).await.map_err(crate::mcp::mcp_err)?;
		let o = lens::read_refusal(lens, &out, i);
		obs.push(o.clone());
		if !o.ok() {
			plan.state = if i == 0 { PlanState::Refused { why: o.clone() } } else { PlanState::Partial { done: i, why: o.clone() } };
			plan.event(format!("refused at step {i}"));
			plan.save(log)?;
			return Ok((plan, obs));
		}
	}
	plan.state = PlanState::Done;
	plan.event("done");
	plan.save(log)?;
	Ok((plan, obs))
}
