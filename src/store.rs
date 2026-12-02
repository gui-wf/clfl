//! Where clfl keeps things, with what modes. Dirs 0700, files 0600 at create, atomic rename.
//! Credentials refuse to load when their mode is wider than 0600.

use crate::error::{ClflError, Code};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const DEFAULT_SERVER: &str = "https://mcp.cloudflare.com/mcp";

#[derive(Clone, Debug)]
pub struct Store {
	pub config: PathBuf,
	pub state: PathBuf,
	pub cache: PathBuf,
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
	let base = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| {
		PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into())).join(fallback)
	});
	base.join("clfl")
}

impl Store {
	pub fn open() -> Result<Store, ClflError> {
		let s = Store {
			config: xdg("XDG_CONFIG_HOME", ".config"),
			state: xdg("XDG_STATE_HOME", ".local/state"),
			cache: xdg("XDG_CACHE_HOME", ".cache"),
		};
		for d in [&s.config, &s.state, &s.cache, &s.state.join("plans"), &s.state.join("pending"), &s.state.join("questions")] {
			mkdir(d)?;
		}
		Ok(s)
	}

	pub fn server(&self) -> String {
		fs::read_to_string(self.config.join("server")).map(|s| s.trim().to_string()).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_SERVER.into())
	}
	pub fn set_server(&self, url: &str) -> Result<(), ClflError> {
		write_atomic(&self.config.join("server"), format!("{url}\n").as_bytes())
	}
	/// A short stable key for per-server cache files.
	pub fn server_key(&self) -> String {
		hex(&Sha256::digest(self.server().as_bytes())[..6])
	}
	pub fn creds_path(&self) -> PathBuf {
		self.state.join("credentials.json")
	}
	pub fn cache_file(&self, name: &str) -> PathBuf {
		self.cache.join(format!("{name}-{}.json", self.server_key()))
	}
}

pub fn hex(b: &[u8]) -> String {
	b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn random_hex(n: usize) -> String {
	let mut b = vec![0u8; n];
	getrandom::fill(&mut b).expect("os randomness");
	hex(&b)
}

pub fn mkdir(d: &Path) -> Result<(), ClflError> {
	fs::create_dir_all(d).map_err(|e| ClflError::io(e, &d.display().to_string()))?;
	fs::set_permissions(d, fs::Permissions::from_mode(0o700)).map_err(|e| ClflError::io(e, "chmod"))
}

/// Write to a temp file created 0600, then rename over the target.
pub fn write_atomic(p: &Path, bytes: &[u8]) -> Result<(), ClflError> {
	let tmp = p.with_extension(format!("tmp{}", random_hex(3)));
	let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|e| ClflError::io(e, "write"))?;
	f.write_all(bytes).and_then(|_| f.sync_all()).map_err(|e| ClflError::io(e, "write"))?;
	fs::rename(&tmp, p).map_err(|e| ClflError::io(e, "rename"))
}

pub fn write_json<T: Serialize>(p: &Path, v: &T) -> Result<(), ClflError> {
	write_atomic(p, &serde_json::to_vec_pretty(v).expect("serialisable"))
}

pub fn read_json<T: DeserializeOwned>(p: &Path) -> Option<T> {
	let b = fs::read(p).ok()?;
	serde_json::from_slice(&b).ok()
}

/// Like read_json, but refuses a file anyone but the owner can read.
pub fn read_secret_json<T: DeserializeOwned>(p: &Path) -> Result<Option<T>, ClflError> {
	let m = match fs::metadata(p) {
		Ok(m) => m,
		Err(_) => return Ok(None),
	};
	if m.permissions().mode() & 0o077 != 0 {
		return Err(ClflError::new(Code::Usage, "unsafe_mode", format!("{} is readable by others (mode {:o}); refusing to load it", p.display(), m.permissions().mode() & 0o777))
			.next(format!("chmod 600 {}", p.display())));
	}
	Ok(read_json(p))
}

/// An exclusive lock held until the returned file is dropped.
pub fn lock(p: &Path) -> Result<File, ClflError> {
	let f = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(p).map_err(|e| ClflError::io(e, "lock"))?;
	f.lock().map_err(|e| ClflError::io(e, "lock"))?;
	Ok(f)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn atomic_write_is_0600_and_wide_mode_is_refused() {
		let d = std::env::temp_dir().join(format!("clfl-store-{}", random_hex(4)));
		mkdir(&d).unwrap();
		let p = d.join("c.json");
		write_json(&p, &serde_json::json!({"a": 1})).unwrap();
		assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
		assert!(read_secret_json::<serde_json::Value>(&p).unwrap().is_some());
		fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
		assert_eq!(read_secret_json::<serde_json::Value>(&p).unwrap_err().kind, "unsafe_mode");
		fs::remove_dir_all(d).unwrap();
	}
}
