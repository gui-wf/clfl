//! Corrections and aliases: how clfl learns the user's words. A correction stores the phrase and
//! the operation id, never argument values (open question 12). An entry whose operation is gone
//! is stale and skipped.

use crate::error::ClflError;
use crate::repertoire::{OpId, Repertoire};
use crate::store::{self, Store};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
	pub id: u64,
	pub phrase: String,
	pub op: OpId,
	pub at: u64,
}

pub struct History {
	pub(crate) path: PathBuf,
	pub entries: Vec<Entry>,
}

pub struct HistoryHit {
	#[allow(dead_code)]
	pub entry: u64,
	pub op: OpId,
}

/// The phrase a correction is keyed by: free words only, lowercased, `key=value` dropped.
pub fn phrase(words: &[String]) -> String {
	words.iter().filter(|w| !w.contains('=')).map(|w| w.to_lowercase()).collect::<Vec<_>>().join(" ")
}

impl History {
	pub fn open(st: &Store) -> History {
		let path = st.state.join("history.json");
		let entries = store::read_json(&path).unwrap_or_default();
		History { path, entries }
	}

	/// The newest live entry for this phrase.
	pub fn alias(&self, phrase: &str, rep: &Repertoire) -> Option<HistoryHit> {
		self.entries.iter().rev().find(|e| e.phrase == phrase && rep.op(&e.op).is_some()).map(|e| HistoryHit { entry: e.id, op: e.op.clone() })
	}

	pub fn correct(&mut self, said: &str, now: &OpId) -> Result<u64, ClflError> {
		let id = self.entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
		self.entries.push(Entry { id, phrase: said.into(), op: now.clone(), at: crate::auth::now() });
		store::write_json(&self.path, &self.entries)?;
		Ok(id)
	}
}

/// The last interpretation, so `clfl no ...` knows what it corrects.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Last {
	pub phrase: String,
	pub op: OpId,
	pub name: String,
}

pub fn set_last(st: &Store, l: &Last) -> Result<(), ClflError> {
	store::write_json(&st.state.join("last.json"), l)
}

pub fn last(st: &Store) -> Option<Last> {
	store::read_json(&st.state.join("last.json"))
}
