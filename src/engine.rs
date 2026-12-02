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
	fn decide(&self, state: &str, choices: &[String]) -> impl Future<Output = Result<Vec<f32>, EngineGap>>;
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

/// The first JSON object in a model's text.
pub fn first_object(text: &str) -> Option<Value> {
	let start = text.find('{')?;
	let mut de = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
	de.next()?.ok().filter(Value::is_object)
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
	async fn generate(&self, prompt: &str, schema: &Value) -> Result<(Value, String), EngineGap> {
		let sys = format!(
			"Fill the arguments of one API operation from the user's request. Reply with one JSON object only, matching this JSON Schema, using only values the request states. Omit what it does not state.\nSchema: {schema}"
		);
		let prompt = prompt.to_string();
		let schema = schema.clone();
		let text = self
			.with_client(move |c| {
				let mut req = gpud::GenerateRequest::chat(gpud::GRANITE_LM, vec![gpud::Message::new("system", &sys), gpud::Message::new("user", &prompt)]);
				req.max_tokens = 300;
				c.generate(&req, "clfl").map(|r| r.out.text)
			})
			.await?;
		let v = first_object(&text).ok_or_else(|| EngineGap::Failed("the model returned no JSON object".into()))?;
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
		assert_eq!(EngineGap::NoEngine.note("meaning"), "did not try meaning (no engine)");
	}
	#[test]
	fn first_object_skips_prose() {
		assert_eq!(first_object("sure: {\"a\": 1} done").unwrap()["a"], 1);
		assert!(first_object("no json").is_none());
	}
}
