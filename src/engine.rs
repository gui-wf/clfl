//! The inference boundary. All model calls go through `Engine`; the core links no model runtime.
//! A missing engine or op is a gap that skips a stage, never a failed command, and never a fake
//! result.

use crate::guard;
use serde_json::Value;
use spirivia_infer_client as gpud;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum EngineGap {
	NoEngine,
	NoOp(&'static str),
	Failed(String),
}

impl EngineGap {
	/// The note a user sees next to a question or near answer.
	pub fn note(&self, stage: &str) -> String {
		match self {
			EngineGap::NoEngine => format!("did not try {stage} (no engine)"),
			EngineGap::NoOp(op) => format!("did not try {stage} (the engine has no {op} op)"),
			EngineGap::Failed(e) => format!("did not finish {stage} (engine: {e})"),
		}
	}
}

pub trait Engine {
	fn name(&self) -> String;
	fn embed(&self, texts: &[String]) -> impl Future<Output = Result<Vec<Vec<f32>>, EngineGap>>;
	/// The NLI check before a meaning-only read runs. Not called yet: meaning never admits a read
	/// (eval/tolerance), so there is nothing for it to check.
	#[allow(dead_code)]
	fn entails(&self, premise: &str, hypothesis: &str) -> impl Future<Output = Result<f32, EngineGap>>;
	/// The pointer-head decision model (Strands Decider). Not called: gpud has no `decide` op (open
	/// question 7). When it lands, a meaning read may auto-run only when its bare-option pick is at
	/// `decide_read_min` and agrees with `pick` (eval/decide/RESULTS-xp.md: 0 wrong over 148 asks).
	#[allow(dead_code)]
	fn decide(&self, state: &str, choices: &[String]) -> impl Future<Output = Result<Vec<f32>, EngineGap>>;
	/// The generative model picks one of `choices` (option, description), or none (`Ok(None)`). It orders
	/// the question and never admits: it has no calibrated confidence (eval/decide/RESULTS-xp.md).
	fn pick(&self, said: &str, choices: &[(String, String)]) -> impl Future<Output = Result<Option<usize>, EngineGap>>;
	/// The ask rewritten into Cloudflare's own words (verb + noun), for the meaning shortlist only.
	/// It never selects anything itself (eval/decide/RESULTS-xp.md).
	fn rewrite(&self, said: &str) -> impl Future<Output = Result<String, EngineGap>>;
	/// Fill a JSON object under `schema`. Returns the value and the model that made it. The core
	/// validates it; nothing generated is ever run without the Guard.
	fn generate(&self, prompt: &str, schema: &Value) -> impl Future<Output = Result<(Value, String), EngineGap>>;
}

/// spirivia-gpud over its socket, or nothing.
pub enum AnyEngine {
	None,
	Spirivia { socket: PathBuf },
}

impl AnyEngine {
	/// The engine when its socket exists and `engine=off` was not said. Nothing is loaded here.
	pub fn detect(off: bool) -> AnyEngine {
		if off {
			return AnyEngine::None;
		}
		let socket = gpud::default_socket();
		if socket.exists() { AnyEngine::Spirivia { socket } } else { AnyEngine::None }
	}

	async fn with_client<T: Send + 'static>(&self, f: impl FnOnce(&mut gpud::Client) -> Result<T, gpud::Error> + Send + 'static) -> Result<T, EngineGap> {
		let AnyEngine::Spirivia { socket } = self else { return Err(EngineGap::NoEngine) };
		let socket = socket.clone();
		tokio::task::spawn_blocking(move || {
			let mut c = gpud::Client::connect(&socket).map_err(|e| EngineGap::Failed(format!("{e:?}")))?;
			c.set_timeout(Some(Duration::from_secs(120))).map_err(|e| EngineGap::Failed(format!("{e:?}")))?;
			f(&mut c).map_err(|e| EngineGap::Failed(format!("{e:?}")))
		})
		.await
		.map_err(|e| EngineGap::Failed(e.to_string()))?
	}
}

/// The rewrite prompt measured in eval/decide/run_xp.py (prompt 2). Prompt 1 also offered "none" and the
/// model said it for 59 of 94 answerable asks, so this one always rewrites. The examples avoid every eval label.
const REWRITE_SYS: &str = "You map a request to the Cloudflare API operation it most likely means. Answer with one short operation summary in English, in Cloudflare's own words (verb + Cloudflare noun), nothing else.";
const REWRITE_SHOTS: [(&str, &str); 3] = [
	("show my spectrum apps", "List Spectrum applications"),
	("apaga a regra de limite de pedidos", "Delete a rate limit"),
	("kick the stale origin certificate", "Revoke Origin CA certificate"),
];

/// The pick prompt measured as `gp10` in eval/decide/run_xp.py.
const PICK_SYS: &str = "A user asked for something in the Cloudflare API. Below are numbered options. Answer with the number of the option the request means, or 0 if none of them is what they mean. Answer with the number only.";

/// The option a pick reply names: the digits of its first word, 1-based; 0, out of range or no number is none.
pub fn read_pick(text: &str, n: usize) -> Option<usize> {
	let digits: String = text.split_whitespace().next()?.chars().filter(char::is_ascii_digit).collect();
	digits.parse::<usize>().ok().filter(|&k| k >= 1 && k <= n).map(|k| k - 1)
}

/// The schema stage 5 sends: the op's closed input schema narrowed to the required keys the words
/// left open, which is all `resolve` reads from the reply. The whole schema made the model write every
/// optional field too (eval/fill/RESULTS.md).
pub fn fill_schema(closed: &Value, missing: &[String]) -> Value {
	let mut s = closed.clone();
	if let Some(o) = s.as_object_mut() {
		let props = o.get("properties").and_then(Value::as_object).map(|ps| ps.iter().filter(|(k, _)| missing.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
		o.insert("properties".into(), Value::Object(props));
		o.insert("required".into(), Value::Array(missing.iter().map(|m| Value::String(m.clone())).collect()));
		o.insert("additionalProperties".into(), Value::Bool(false));
	}
	s
}

impl Engine for AnyEngine {
	fn name(&self) -> String {
		match self {
			AnyEngine::None => "none".into(),
			AnyEngine::Spirivia { .. } => "spirivia-gpud".into(),
		}
	}
	async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EngineGap> {
		let texts = texts.to_vec();
		self.with_client(move |c| c.embed_text(&texts).map(|r| r.0)).await
	}
	async fn entails(&self, _premise: &str, _hypothesis: &str) -> Result<f32, EngineGap> {
		match self {
			AnyEngine::None => Err(EngineGap::NoEngine),
			// gpud has no NLI op yet (design.md 8); the read that needed it becomes a question
			AnyEngine::Spirivia { .. } => Err(EngineGap::NoOp("entails")),
		}
	}
	async fn decide(&self, _state: &str, _choices: &[String]) -> Result<Vec<f32>, EngineGap> {
		match self {
			AnyEngine::None => Err(EngineGap::NoEngine),
			// proposed on spirivia, not built (open question 7)
			AnyEngine::Spirivia { .. } => Err(EngineGap::NoOp("decide")),
		}
	}
	async fn rewrite(&self, said: &str) -> Result<String, EngineGap> {
		let mut msgs = vec![gpud::Message::new("system", REWRITE_SYS)];
		for (u, a) in REWRITE_SHOTS {
			msgs.push(gpud::Message::new("user", u));
			msgs.push(gpud::Message::new("assistant", a));
		}
		msgs.push(gpud::Message::new("user", said));
		let text = self
			.with_client(move |c| {
				let mut req = gpud::GenerateRequest::chat(gpud::GRANITE_LM, msgs);
				req.max_tokens = 24;
				req.temperature = 0.0;
				req.stop = vec!["\n".into()];
				c.generate(&req, "clfl-rewrite").map(|r| r.out.text)
			})
			.await?;
		let t = text.trim().trim_matches(|c: char| c == '.' || c == '"' || c == '\'').to_string();
		if t.is_empty() { Err(EngineGap::Failed("the model returned no rewrite".into())) } else { Ok(t) }
	}
	async fn pick(&self, said: &str, choices: &[(String, String)]) -> Result<Option<usize>, EngineGap> {
		let list: String = choices.iter().enumerate().map(|(i, (o, d))| format!("\n{}. {o} - {d}", i + 1)).collect();
		let user = format!("Request: {said}\n\nOptions:\n0. none of these{list}");
		let text = self
			.with_client(move |c| {
				let mut req = gpud::GenerateRequest::chat(gpud::GRANITE_LM, vec![gpud::Message::new("system", PICK_SYS), gpud::Message::new("user", &user)]);
				req.max_tokens = 8;
				req.temperature = 0.0;
				c.generate(&req, "clfl-pick").map(|r| r.out.text)
			})
			.await?;
		Ok(read_pick(&text, choices.len()))
	}
	async fn generate(&self, prompt: &str, schema: &Value) -> Result<(Value, String), EngineGap> {
		let sys = format!(
			"Fill the arguments of one API operation from the user's request. Reply with one JSON object only, matching this JSON Schema, using only values the request states. Omit what it does not state.\nSchema: {schema}"
		);
		let prompt = prompt.to_string();
		let schema = schema.clone();
		let constraint = schema.clone();
		let (text, finish) = self
			.with_client(move |c| {
				let mut req = gpud::GenerateRequest::chat(gpud::GRANITE_LM, vec![gpud::Message::new("system", &sys), gpud::Message::new("user", &prompt)]);
				req.max_tokens = 300;
				req.schema = Some(constraint);
				// the client refuses a reply that is not `constrained` (a worker older than the schema field)
				c.generate(&req, "clfl").map(|r| (r.out.text, r.out.finish_reason))
			})
			.await?;
		// a constrained `stop` reply is the value itself; a `length` one is a valid prefix only
		let v: Value = serde_json::from_str(&text).ok().filter(Value::is_object).ok_or_else(|| EngineGap::Failed(format!("the model's arguments did not finish ({finish})")))?;
		let mut problems = Vec::new();
		guard::validate(&v, &schema, "", 0, &mut problems);
		problems.retain(|p| !p.text().ends_with("is required"));
		if !problems.is_empty() {
			return Err(EngineGap::Failed(format!("the model's arguments do not fit the schema: {}", problems.iter().map(|p| p.text()).collect::<Vec<_>>().join("; "))));
		}
		Ok((v, gpud::GRANITE_LM.into()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn absent_engine_is_a_gap_not_a_result() {
		let e = AnyEngine::detect(true);
		assert!(matches!(e, AnyEngine::None));
		let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
		assert!(matches!(rt.block_on(e.decide("x", &["a".into()])), Err(EngineGap::NoEngine)));
		assert!(matches!(rt.block_on(e.embed(&["a".into()])), Err(EngineGap::NoEngine)));
		assert!(matches!(rt.block_on(e.rewrite("x")), Err(EngineGap::NoEngine)));
		assert!(matches!(rt.block_on(e.pick("x", &[("a".into(), "b".into())])), Err(EngineGap::NoEngine)));
		assert_eq!(EngineGap::NoEngine.note("meaning"), "did not try meaning (no engine)");
	}
	#[test]
	fn pick_reads_the_first_number() {
		assert_eq!(read_pick("3", 10), Some(2));
		assert_eq!(read_pick("3.", 10), Some(2));
		assert_eq!(read_pick("0", 10), None);
		assert_eq!(read_pick("11", 10), None);
		assert_eq!(read_pick("none", 10), None);
	}
	#[test]
	fn fill_schema_keeps_only_the_open_keys_closed() {
		let closed = serde_json::json!({"type": "object", "properties": {"zone_id": {"type": "string"}, "body": {"type": "object"}}, "required": ["zone_id"], "additionalProperties": false});
		let s = fill_schema(&closed, &["zone_id".into()]);
		assert_eq!(s["properties"].as_object().unwrap().len(), 1);
		assert_eq!(s["required"], serde_json::json!(["zone_id"]));
		assert_eq!(s["additionalProperties"], false);
	}
	/// Live: one stage 5 fill on a real engine. `CLFL_TEST_GPU_SOCKET=<socket> cargo test -- --ignored live_fill`
	#[test]
	#[ignore]
	fn live_fill_is_constrained_to_the_open_keys() {
		let socket = std::env::var("CLFL_TEST_GPU_SOCKET").expect("CLFL_TEST_GPU_SOCKET").into();
		let closed = guard::close(&serde_json::json!({"type": "object", "properties": {"zone_id": {"type": "string"}, "body": {"type": "object", "properties": {"purge_everything": {"type": "boolean"}}}}, "required": ["zone_id"]}));
		let e = AnyEngine::Spirivia { socket };
		let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
		let (v, _) = rt.block_on(e.generate("purge everything in the cache of abicoca.pt", &fill_schema(&closed, &["zone_id".into()]))).unwrap();
		assert_eq!(v, serde_json::json!({"zone_id": "abicoca.pt"}));
	}
}
