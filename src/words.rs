//! The word grammar. Intent words first; options in any common spelling (decision 0010):
//! `dry`, `dry run`, `dryrun`, `dry-run`, `--dry-run`, `-n` all mean the same, and a misspelt flag
//! is read by form evidence at the measured threshold, with the reading echoed.

use crate::admit::form_score;

#[derive(Debug, Default, Clone)]
pub struct Opts {
	pub json: bool,
	pub dry: bool,
	/// every field of a read reply, not the compact rows
	pub full: bool,
	pub yes: bool,
	pub undo: bool,
	pub engine_off: bool,
	pub headless: bool,
	pub account: Option<String>,
	/// `finish=<address>`: the address a consent landed on (`login finish=`, `run <plan> finish=`).
	pub finish: Option<String>,
	/// `login <scopes> for 2h`: how long a standing login lasts.
	pub for_secs: Option<u64>,
	/// How option words were read, when not exact ("--dyr-run" read as dry run).
	pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
	Empty,
	Help,
	Server(Option<String>),
	Login { scopes: Vec<String>, finish: Option<String> },
	Logout,
	Whoami,
	Tools,
	Run { plan: String },
	Show { plan: String },
	Answer { question: String, n: usize },
	No { words: Vec<String> },
	Method { method: String, path: String, rest: Vec<String> },
	Intent { words: Vec<String> },
}

const OPTIONS: &[(&str, &[&str])] = &[
	("json", &["json", "--json", "-j"]),
	("dry", &["dry", "--dry-run", "dry-run", "dryrun", "--dryrun", "--dry", "-n"]),
	("full", &["full", "--full", "all-fields"]),
	("yes", &["yes", "--yes", "-y"]),
	("undo", &["undo", "--undo"]),
	("headless", &["headless", "--headless", "--no-browser"]),
	("engine_off", &["engine=off", "--engine=off", "--no-engine", "noengine"]),
];

fn set(o: &mut Opts, name: &str) {
	match name {
		"json" => o.json = true,
		"dry" => o.dry = true,
		"full" => o.full = true,
		"yes" => o.yes = true,
		"undo" => o.undo = true,
		"headless" => o.headless = true,
		"engine_off" => o.engine_off = true,
		_ => {}
	}
}

/// Split options out of the words. Returns the remaining words in order.
pub fn take_options(argv: &[String], o: &mut Opts) -> Vec<String> {
	let mut rest = Vec::new();
	let mut i = 0;
	while i < argv.len() {
		let w = &argv[i];
		let lw = w.to_lowercase();
		if lw == "dry" && argv.get(i + 1).map(|x| x.to_lowercase()) == Some("run".into()) {
			o.dry = true;
			i += 2;
			continue;
		}
		if lw.starts_with("finish=") || lw.starts_with("--finish=") {
			o.finish = w.split_once('=').map(|x| x.1.to_string());
			i += 1;
			continue;
		}
		if let Some(v) = lw.strip_prefix("account=").or_else(|| lw.strip_prefix("--account=")) {
			o.account = Some(v.to_string());
			i += 1;
			continue;
		}
		if let Some((name, _)) = OPTIONS.iter().find(|(_, sp)| sp.contains(&lw.as_str())) {
			set(o, name);
			i += 1;
			continue;
		}
		// form evidence only for words that look like flags, so intent words are never taken
		if lw.starts_with('-') && lw.len() > 3 {
			let bare = lw.trim_start_matches('-');
			let best = OPTIONS
				.iter()
				.flat_map(|(n, sp)| sp.iter().map(move |s| (n, *s)))
				.filter(|(_, s)| s.trim_start_matches('-').len() > 3)
				.filter_map(|(n, s)| form_score(bare, s.trim_start_matches('-')).map(|sc| (sc, n, s)))
				.max_by(|a, b| a.0.total_cmp(&b.0));
			if let Some((sc, n, s)) = best {
				o.notes.push(format!("\"{w}\" read as {s} (form {sc:.2})"));
				set(o, n);
				i += 1;
				continue;
			}
		}
		rest.push(w.clone());
		i += 1;
	}
	rest
}

/// `2h`, `30m`, `90s`, `1d`, `2hours`, `45 min`: seconds. A bare number is minutes.
pub fn duration(s: &str) -> Option<u64> {
	let s = s.trim().to_lowercase();
	let n: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
	let unit = s[n.len()..].trim();
	let k = match unit.chars().next() {
		None => 60,
		Some('s') => 1,
		Some('m') => 60,
		Some('h') => 3600,
		Some('d') => 86400,
		_ => return None,
	};
	n.parse::<u64>().ok().filter(|v| *v > 0).map(|v| v * k)
}

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"];

pub fn parse(argv: &[String]) -> (Command, Opts) {
	let mut o = Opts::default();
	let w = take_options(argv, &mut o);
	let Some(head) = w.first() else { return (Command::Empty, o) };
	let tail: Vec<String> = w[1..].to_vec();
	let cmd = match head.to_lowercase().as_str() {
		"help" | "--help" | "-h" | "-?" | "usage" if tail.is_empty() => Command::Help,
		"server" => Command::Server(tail.first().cloned()),
		"login" => {
			let mut scopes = tail.clone();
			// `for 2h` (or `for 2 hours`) at the end: a standing login with an end
			if let Some(i) = scopes.iter().rposition(|x| x.eq_ignore_ascii_case("for"))
				&& let Some(secs) = duration(&scopes[i + 1..].join(""))
			{
				o.for_secs = Some(secs);
				scopes.truncate(i);
			}
			Command::Login { scopes, finish: o.finish.clone() }
		}
		"logout" => Command::Logout,
		"whoami" => Command::Whoami,
		"tools" => Command::Tools,
		"run" if !tail.is_empty() => Command::Run { plan: tail[0].clone() },
		"show" if !tail.is_empty() && tail[0].starts_with('p') && tail.len() == 1 => Command::Show { plan: tail[0].clone() },
		"answer" if tail.len() == 2 => match tail[1].parse() {
			Ok(n) => Command::Answer { question: tail[0].clone(), n },
			Err(_) => Command::Intent { words: w.clone() },
		},
		"no" if !tail.is_empty() => Command::No { words: tail },
		m if METHODS.contains(&m.to_uppercase().as_str()) && head.chars().all(|c| c.is_ascii_uppercase()) && tail.first().is_some_and(|p| p.starts_with('/')) => {
			Command::Method { method: m.to_uppercase(), path: tail[0].clone(), rest: tail[1..].to_vec() }
		}
		_ => Command::Intent { words: w.clone() },
	};
	(cmd, o)
}

#[cfg(test)]
mod tests {
	use super::*;
	fn p(s: &str) -> (Command, Opts) {
		parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
	}
	#[test]
	fn dry_in_every_spelling() {
		for s in ["purge cache x dry", "purge cache x dry run", "purge cache x --dry-run", "purge cache x dryrun", "purge cache x -n", "purge cache x --dyr-run"] {
			let (c, o) = p(s);
			assert!(o.dry, "{s}");
			assert_eq!(c, Command::Intent { words: vec!["purge".into(), "cache".into(), "x".into()] }, "{s}");
		}
	}
	#[test]
	fn heads() {
		assert_eq!(p("run p1a2 yes").0, Command::Run { plan: "p1a2".into() });
		assert!(p("run p1a2 yes").1.yes);
		assert_eq!(p("GET /zones").0, Command::Method { method: "GET".into(), path: "/zones".into(), rest: vec![] });
		assert!(matches!(p("get my zones").0, Command::Intent { .. }));
		assert_eq!(p("--help").0, Command::Help);
		assert_eq!(p("-h").0, Command::Help);
		assert!(matches!(p("help me list zones").0, Command::Intent { .. }));
		assert!(matches!(p("show dns entries abicoca.pt").0, Command::Intent { .. }));
		assert_eq!(p("login finish=http://x/cb?code=1").0, Command::Login { scopes: vec![], finish: Some("http://x/cb?code=1".into()) });
		assert_eq!(p("run p1a2 finish=http://x/cb?code=A").1.finish.as_deref(), Some("http://x/cb?code=A"));
		let (c, o) = p("login dns.write for 2h");
		assert_eq!(c, Command::Login { scopes: vec!["dns.write".into()], finish: None });
		assert_eq!(o.for_secs, Some(7200));
		assert_eq!(p("login dns.write for 90 s").1.for_secs, Some(90));
	}
	#[test]
	fn intent_words_are_not_taken_as_flags() {
		let (c, o) = p("list dryers");
		assert!(!o.dry);
		assert!(matches!(c, Command::Intent { .. }));
	}
}
