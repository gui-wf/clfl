//! Admission: turns the evidence of the cascade into run (reads only), propose, ask, or near.
//! The thresholds are measured, not chosen (eval/tolerance/RESULTS.md, eval/decide/RESULTS.md).

use crate::plan::Plan;
use crate::repertoire::OpId;
use serde::{Deserialize, Serialize};

/// Jaro-Winkler at or above which form evidence counts: the zero-wrong threshold on 6016
/// Cloudflare strings and 170 queries (eval/tolerance, 2026-12-01). Below it, form counts for nothing.
pub const FORM_JW: f64 = 0.9315;
/// Normalised Damerau-Levenshtein similarity that must also be exceeded: noise reached exactly
/// 0.75 in the same run, so 0.75 itself is noise. It is the second check (design.md 4).
pub const FORM_DL: f64 = 0.75;
/// A decision model pick auto-resolves a read only at or above this probability, never a write
/// (eval/decide, 2026-12-02: wrong picks reached 0.89).
pub const DECIDE_READ_MIN: f32 = 0.90;

/// Form evidence for `said` against `known`, lowercased. Some(Jaro-Winkler) when both checks pass.
pub fn form_score(said: &str, known: &str) -> Option<f64> {
	let (a, b) = (said.to_lowercase(), known.to_lowercase());
	if a == b {
		return Some(1.0);
	}
	let jw = strsim::jaro_winkler(&a, &b);
	let dl = strsim::normalized_damerau_levenshtein(&a, &b);
	(jw >= FORM_JW && dl > FORM_DL).then_some(jw)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Admission {
	pub form_jw: f64,
	pub form_dl: f64,
	/// Meaning may auto-run reads only when the model's synonym and noise bands are disjoint. They
	/// overlap for LaBSE on Cloudflare's vocabulary, and the engine's embedder is unmeasured.
	pub meaning_reads_allowed: bool,
	pub decide_read_min: f32,
}

impl Default for Admission {
	fn default() -> Self {
		Admission { form_jw: FORM_JW, form_dl: FORM_DL, meaning_reads_allowed: false, decide_read_min: DECIDE_READ_MIN }
	}
}

/// What one choice of a question does when picked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Then {
	/// Use this operation for the words.
	Op(OpId),
	/// Read this key as that field.
	Key { from: String, to: String },
	/// Say the same words again with these added (`zone_id=abicoca.pt`): the user's choice makes the
	/// value typed, whatever suggested it.
	Say { op: OpId, words: Vec<String> },
	/// Say the same words again, with these as the words a lens shape picks its rows by.
	Pick { op: OpId, words: Vec<String> },
	/// Say it in other words.
	Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Choice {
	pub n: usize,
	pub text: String,
	pub then: Then,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Question {
	pub id: String,
	pub said: Vec<String>,
	pub text: String,
	pub choices: Vec<Choice>,
	/// Why this is a question and not an answer ("did not try meaning (no engine)").
	pub notes: Vec<String>,
}

#[derive(Debug)]
pub enum Outcome {
	RunRead(Plan),
	Propose(Plan),
	Ask(Question),
	Near { said: String, near: Vec<OpId>, guess: Option<OpId>, notes: Vec<String> },
	/// A parameter the words left open that a lens read can fill: run the read, then say it again.
	Lookup(crate::resolve::Pending),
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn measured_threshold_cases() {
		// typos that must pass
		assert!(form_score("recrods", "records").is_some());
		assert!(form_score("skyisnt.blu", "skyisnt.blue").is_some());
		// the noise that set the threshold (eval/tolerance): must not pass
		assert!(form_score("list kv stores", "list k2 streams").is_none());
		assert!(form_score("list storage buckets", "list store secrets").is_none());
		// 0.925 Jaro-Winkler: above Memoria's 0.90, below the measured 0.9315
		assert!(form_score("znoe", "zone").is_none());
		assert!(form_score("point", "purge").is_none());
	}
}
