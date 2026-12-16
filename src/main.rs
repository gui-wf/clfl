//! clfl: say what you want done; clfl shows the call and does it once you agree.
//! Parse words, dispatch, render, exit code. The pipeline lives in the modules.
// ClflError carries its next command and extra fields; it is the cold path, so its size is fine.
#![allow(clippy::result_large_err)]

mod admit;
mod auth;
mod engine;
mod error;
mod guard;
mod history;
mod lens;
mod mcp;
mod plan;
mod render;
mod repertoire;
mod resolve;
mod runner;
mod store;
mod words;

use admit::{Admission, Outcome, Question, Then};
use auth::{Bound, Consent, Ensured, Holding, Scope};
use engine::AnyEngine;
use error::{ClflError, Code};
use guard::Problem;
use history::{History, Last};
use lens::Lens;
use mcp::{McpClient, mcp_err};
use plan::{Arg, Plan, PlanState, Provenance};
use render::{Reply, pyjson, say};
use repertoire::{Change, Effect, Invocation, Repertoire};
use resolve::{Context, Input, Pending, Picked, Seen};
use runner::Observation;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use store::Store;
use words::{Command, Opts};

const HELP: &str = "\
clfl: say what you want done on your Cloudflare account, in your own words.

  clfl <words>                 e.g. clfl list my zones / clfl dns records abicoca.pt
                               / clfl purge cache abicoca.pt
  clfl <words> dry             show the plan only; nothing is sent (also: dry run, -n, --dry-run)
  clfl run <plan> yes          ask to run a proposed plan (a write); clfl run <plan> undo yes reverts it
  clfl show <plan>             a saved plan and what happened to it
  clfl answer <question> <n>   pick choice n of a question clfl asked
  clfl no <words>              that reading was wrong; say what you meant
  clfl GET /zones name=x.pt    the exact API form, no guessing; key=value is the query (reads)
                               or the body (writes)
  clfl tools                   every operation the server offers
  clfl whoami                  who you are logged in as, your scopes, and the server's own
                               word on the account when it has a whoami tool
  clfl login [scopes] [for 2h] | logout yes | server [url] | --version

Reads run at once and say how your words were read. Writes never run on their own: they come
back as a plan (exit 11) with its checks and undo. A write runs when the account owner authorizes
it on the server's consent page, for that plan only, and clfl gives the scope back right after;
`clfl run <plan> yes` asks for that. A scope the owner named at `clfl login` (standing, until
logout or the end they gave) runs on `yes` with no click. If you are an agent acting for a
person, show them the plan and the consent link; only their click runs it.

Typos and other spellings are fine (\"dns recrods skyisnt.blu\"); clfl echoes how it read them.
On a terminal clfl prints lines for a person; on a pipe (or with json) one JSON document per reply,
and the \"next\" field is the command that moves forward.
A read shows each row's plain fields and leaves out nested ones and, on a long reply, some
columns or rows (a note says which); add the word full for every field. A name after the
operation's own words keeps only the rows holding it: clfl dns records z.pt www.z.pt
With no zone named, a read runs in every zone and labels each row with its zone:
clfl dns records mx / clfl dns records lifeq-demo. An id you leave out (a record, the account)
is found by a read of what your words name; if that finds none or several, clfl asks.

Exit codes: 0 done, 2 usage or no match (see \"near\"), 3 needs consent (login), 4 refused by
the server, 5 network, 10 question pending, 11 plan proposed and not run.
";

struct App {
	st: Store,
	o: Opts,
	json: bool,
	lens: Option<Lens>,
	engine: AnyEngine,
	changed: Option<Change>,
	/// The `run` words that reach this plan again (`p1a2` or `p1a2 undo`), for the next step.
	run_ref: Option<String>,
}

fn main() {
	let argv: Vec<String> = std::env::args().skip(1).collect();
	if let [a] = argv.as_slice() && matches!(a.as_str(), "--version" | "-V" | "version") {
		println!("clfl {}", env!("CARGO_PKG_VERSION"));
		std::process::exit(0);
	}
	let (cmd, o) = words::parse(&argv);
	if cmd == Command::Help {
		// plain text on a pipe too: it is read once, by a person or an agent, before any JSON
		print!("{HELP}");
		std::process::exit(0);
	}
	let json = o.json || !render::stdout_tty();
	let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
	let reply = rt.block_on(async {
		let st = match Store::open() {
			Ok(s) => s,
			Err(e) => return Reply::new(e.code, e.json(), e.human()),
		};
		// a standing login past the end the person gave is revoked before anything else runs
		let ended = match auth::expire(&st).await {
			Ok(n) => n,
			Err(e) => return Reply::new(e.code, e.json(), e.human()),
		};
		if let Some(n) = &ended {
			say(json, n);
		}
		let lens = lens::find(&st.server(), &st.config);
		let engine = AnyEngine::detect(o.engine_off);
		let mut app = App { st, o, json, lens, engine, changed: None, run_ref: None };
		let mut r = match app.dispatch(cmd).await {
			Ok(r) => r,
			Err(e) => Reply::new(e.code, e.json(), e.human()),
		};
		if let (Some(c), Some(obj)) = (&app.changed, r.json.as_object_mut()) {
			obj.insert("repertoire_changed".into(), serde_json::to_value(c).expect("json"));
		}
		if let (Some(n), Some(obj)) = (&ended, r.json.as_object_mut()) {
			obj.insert("login_ended".into(), json!(n));
		}
		if !app.o.notes.is_empty()
			&& let Some(obj) = r.json.as_object_mut() {
				obj.insert("option_notes".into(), json!(app.o.notes));
			}
		r
	});
	render::emit(&reply, json);
	std::process::exit(reply.code as i32);
}

fn scopes_line(s: &BTreeSet<Scope>) -> String {
	if s.is_empty() { "(none)".into() } else { s.iter().cloned().collect::<Vec<_>>().join(" ") }
}

/// What `answer` and `no` re-run an intent with.
#[derive(Default)]
struct Steer {
	chosen: Option<String>,
	renames: BTreeMap<String, String>,
	/// Values lookup reads found, and keys whose lookup failed.
	filled: BTreeMap<String, Arg>,
	no_lookup: BTreeSet<String>,
}

/// What a lookup read found for the words.
enum Looked {
	Fill(Arg, String),
	Failed(String),
	Ask(Question),
	Each(Vec<serde_json::Map<String, Value>>, Vec<String>),
}

/// Reads of one operation across every row of a lookup run this many at a time.
const EACH_WIDTH: usize = 4;

enum Consented {
	Retry,
	Stop(Reply),
}

impl App {
	async fn dispatch(&mut self, cmd: Command) -> Result<Reply, ClflError> {
		match cmd {
			Command::Help => Ok(Reply::new(Code::Done, json!({"kind": "help", "text": HELP}), HELP)),
			Command::Empty => Err(ClflError::usage("say what you want done, for example: clfl list my zones").next("clfl list my zones")),
			Command::Server(None) => Ok(Reply::new(Code::Done, json!({"kind": "server", "url": self.st.server()}), format!("server: {}", self.st.server()))),
			Command::Server(Some(u)) => self.server(&u),
			Command::Login { scopes, finish } => self.login(scopes, finish).await,
			Command::Logout => self.logout().await,
			Command::Whoami => self.whoami().await,
			Command::Tools => self.tools().await,
			Command::Run { plan } => self.run_saved(&plan).await,
			Command::Show { plan } => self.show(&plan),
			Command::Answer { question, n } => self.answer(&question, n).await,
			Command::No { words } => self.no(words).await,
			Command::Method { method, path, rest } => self.method(&method, &path, rest).await,
			Command::Intent { words } => self.intent(words, Steer::default()).await,
		}
	}

	fn server(&mut self, u: &str) -> Result<Reply, ClflError> {
		let p = url::Url::parse(u).map_err(|e| ClflError::usage(format!("not a URL: {u} ({e})")).next("clfl server https://mcp.cloudflare.com/mcp"))?;
		if !matches!(p.scheme(), "https" | "http") {
			return Err(ClflError::usage(format!("{u}: only http and https servers")));
		}
		if p.scheme() == "http" && !matches!(p.host_str(), Some("127.0.0.1") | Some("localhost") | Some("[::1]")) {
			return Err(ClflError::usage(format!("{u}: plain http is allowed only for 127.0.0.1")));
		}
		self.st.set_server(u)?;
		Ok(Reply::new(Code::Done, json!({"kind": "server", "url": u}), format!("server: {u}")))
	}

	async fn login(&mut self, scopes: Vec<String>, finish: Option<String>) -> Result<Reply, ClflError> {
		let mut notes = Vec::new();
		let json = self.json;
		let sayf = move |l: &str| say(json, l);
		let hold = Holding::Login { for_secs: self.o.for_secs };
		if let Some(f) = finish {
			return match auth::ensure(&BTreeSet::new(), Consent::Finish { redirect: f }, hold, &self.st, &sayf, &mut notes).await? {
				Ensured::Login(g, plan) => Ok(login_reply(&self.st, &g, plan, notes)),
				_ => unreachable!("a login finish returns a login"),
			};
		}
		let needed: BTreeSet<Scope> = scopes.into_iter().collect();
		let headless = self.o.headless || !auth::can_open_browser();
		let how = if headless { Consent::Pending { plan: None } } else { Consent::Browser { show: None } };
		match auth::ensure(&needed, how, hold, &self.st, &sayf, &mut notes).await? {
			Ensured::Login(g, plan) => Ok(login_reply(&self.st, &g, plan, notes)),
			Ensured::Plan(_) => unreachable!("a login never holds a plan grant"),
			Ensured::Pending { url, pending, asking } => Ok(Reply::new(
				Code::NeedsConsent,
				json!({"kind": "consent", "url": url, "pending": pending, "scopes": asking, "notes": notes, "next": "open url, then: clfl login finish=<redirect url>"}),
				format!("open this in a browser and click Authorize:\n  {url}\nthen paste the address you land on:\n  clfl login finish=<that address>"),
			)),
		}
	}

	async fn logout(&mut self) -> Result<Reply, ClflError> {
		if auth::current(&self.st)?.is_none() {
			return Ok(Reply::new(Code::Done, json!({"kind": "logout", "revoked": 0}), "not logged in; nothing to revoke"));
		}
		// Logout revokes the grant at the server and deletes the local store: not undoable, so it
		// waits for a yes like any write. On 2 Dec an agent probing clfl ran a bare `clfl logout`
		// on a pipe with the real HOME and revoked Guilherme's login.
		if !self.o.yes {
			let server = self.st.server();
			if !render::stdin_tty() || self.json {
				return Ok(Reply::new(Code::Proposed, json!({"kind": "error", "code": "needs_yes", "server": server, "next": "clfl logout yes"}), format!("logout revokes your login at {server} and deletes it here. say: clfl logout yes")));
			}
			if !render::is_yes(&render::prompt(&format!("log out of {server} and revoke the login? [y/N]"))) {
				return Ok(Reply::new(Code::Proposed, json!({"kind": "logout", "revoked": 0}), "not logged out"));
			}
		}
		let n = auth::revoke_all(&self.st).await?;
		Ok(Reply::new(Code::Done, json!({"kind": "logout", "revoked": n}), format!("logged out; {n} tokens revoked at the server, local credentials deleted")))
	}

	async fn whoami(&mut self) -> Result<Reply, ClflError> {
		auth::fresh_access(&self.st).await?;
		let c = auth::current(&self.st)?.ok_or_else(|| ClflError::new(Code::NeedsConsent, "not_logged_in", "not logged in").next("clfl login"))?;
		let left = c.expires_at.saturating_sub(auth::now());
		let mut obj = json!({"kind": "whoami", "server": c.server, "scopes": c.scopes(), "expires_in": left, "refreshable": c.refresh.is_some(), "until": c.until});
		let mut text = format!("server: {}\nscopes: {}\nexpires in {left} s{}", c.server, scopes_line(&c.scopes()), if c.refresh.is_some() { ", then refreshes" } else { "" });
		if let Ok((mut mcp, rep)) = self.connect().await {
			// standing write scopes apart from the read ones: these run a write on `yes` with no click
			let standing: BTreeSet<Scope> = c.scopes().into_iter().filter(|s| rep.write_capable(s)).collect();
			if !standing.is_empty() {
				text.push_str(&format!("\nstanding write scopes: {} ({}); a write they cover runs on yes, with no click", scopes_line(&standing), until_text(c.until)));
			}
			obj["standing_write"] = json!(standing);
			// who the grant belongs to, when the server says it itself: a read tool named whoami
			// (agents asked "which account am I logged into" and went to GET /user and GET /accounts)
			if rep.ops.iter().any(|o| o.name == "whoami" && o.effect == Effect::Read && matches!(o.via, Invocation::Tool { .. }))
				&& let Ok(out) = mcp.call_tool("whoami", &json!({})).await
				&& !out.is_error
			{
				let id = out.structured.unwrap_or_else(|| serde_json::from_str(&out.text).unwrap_or(Value::String(out.text)));
				text = format!("identity: {}\n{text}", pyjson(&id));
				obj["identity"] = id;
			}
		}
		Ok(Reply::new(Code::Done, obj, text))
	}

	/// A valid login, a client, and the repertoire as the server states it now.
	async fn connect(&mut self) -> Result<(McpClient, Repertoire), ClflError> {
		let token = auth::fresh_access(&self.st).await?;
		let server = self.st.server();
		let mut mcp = McpClient::new(&server, token, Some(self.st.clone()));
		#[derive(serde::Serialize, serde::Deserialize)]
		struct MetaCache {
			at: u64,
			scopes: BTreeSet<Scope>,
		}
		let mp = self.st.cache_file("meta");
		let scopes = match store::read_json::<MetaCache>(&mp).filter(|m| auth::now() < m.at + 86400) {
			Some(m) => m.scopes,
			None => match auth::metadata(&server).await {
				Ok(m) => {
					let s: BTreeSet<Scope> = m.scopes_supported.into_iter().collect();
					store::write_json(&mp, &MetaCache { at: auth::now(), scopes: s.clone() })?;
					s
				}
				Err(_) => BTreeSet::new(),
			},
		};
		let mut rep = repertoire::discover(&mut mcp, self.lens.as_ref(), &self.st, scopes).await.map_err(mcp_err)?;
		let learned: BTreeMap<String, Scope> = store::read_json(&self.st.cache_file("learned")).unwrap_or_default();
		for op in rep.ops.iter_mut() {
			// a refusal the server gave is its own word, while the scope is still one it offers
			if op.needs.is_none()
				&& let Some(s) = learned.get(&op.id)
				&& (rep.scopes_supported.is_empty() || rep.scopes_supported.contains(s)) {
					op.needs = Some(BTreeSet::from([s.clone()]));
				}
		}
		rep.derive_write_needs();
		if let Some(c) = rep.changed.take() {
			say(self.json, &format!("repertoire changed ({} -> {}): added {:?} removed {:?} changed {:?}", c.from, c.to, c.added, c.removed, c.changed));
			self.changed = Some(c);
		}
		Ok((mcp, rep))
	}

	fn learn(&self, op: &str, scope: &str) -> Result<(), ClflError> {
		let p = self.st.cache_file("learned");
		let mut m: BTreeMap<String, Scope> = store::read_json(&p).unwrap_or_default();
		m.insert(op.into(), scope.into());
		store::write_json(&p, &m)
	}

	async fn tools(&mut self) -> Result<Reply, ClflError> {
		let (_, rep) = self.connect().await?;
		let tools: Vec<&repertoire::Op> = rep.ops.iter().filter(|o| matches!(o.via, Invocation::Tool { .. })).collect();
		let lensed = rep.ops.len() - tools.len();
		let list: Vec<Value> = tools.iter().map(|o| json!({"name": o.name, "effect": o.effect, "summary": o.summary, "input": o.input})).collect();
		let mut human: Vec<String> = tools.iter().map(|o| format!("{:24} {:7}  {}", o.name, o.effect.word(), o.summary.chars().take(70).collect::<String>())).collect();
		if let Some(l) = &self.lens {
			human.push(format!("{lensed} operations behind the {} lens", l.name));
		}
		Ok(Reply::new(
			Code::Done,
			json!({"kind": "tools", "server": rep.server, "fingerprint": rep.fingerprint, "tools": list, "lens": self.lens.as_ref().map(|l| &l.name), "lens_operations": lensed}),
			human.join("\n"),
		))
	}

	async fn intent(&mut self, words: Vec<String>, mut steer: Steer) -> Result<Reply, ClflError> {
		let (mut mcp, rep) = self.connect().await?;
		// a quoted sentence arrives as one argv word; the stages read words, so split it
		let words: Vec<String> = words.iter().flat_map(|w| w.split_whitespace().map(String::from)).collect();
		let input = Input { raw: words.join(" "), words };
		let hist = History::open(&self.st);
		let lookups = self.lens.as_ref().map(|l| l.lookups.clone()).unwrap_or_default();
		let mut looked: Vec<String> = Vec::new();
		// each round fills one open key by a read, then the words are read again with it
		for _ in 0..=lookups.len() {
			let seen = Seen::load(&self.st);
			let cx = Context {
				input: &input,
				rep: &rep,
				history: &hist,
				engine: &self.engine,
				seen: &seen,
				chosen: steer.chosen.clone(),
				renames: steer.renames.clone(),
				lookups: &lookups,
				filled: steer.filled.clone(),
				no_lookup: steer.no_lookup.clone(),
			};
			match resolve::resolve(cx, &Admission::default()).await? {
				Outcome::Lookup(p) => match self.look(&p, &input, &mut mcp, &rep).await {
					Looked::Fill(arg, note) => {
						looked.push(note);
						steer.filled.insert(p.key.clone(), arg);
						steer.chosen = Some(p.op.clone());
					}
					Looked::Failed(note) => {
						looked.push(note);
						steer.no_lookup.insert(p.key.clone());
						steer.chosen = Some(p.op.clone());
					}
					Looked::Ask(mut q) => {
						q.notes.splice(0..0, looked);
						return self.ask(q);
					}
					Looked::Each(rows, left) => return self.each(&p, rows, left, looked, mcp, &rep).await,
				},
				Outcome::RunRead(mut plan) => {
					plan.notes.splice(0..0, looked);
					if self.o.dry {
						return self.propose(plan, &mut mcp, &rep).await;
					}
					let notes = if plan.notes.is_empty() { String::new() } else { format!("  ({})", plan.notes.join("; ")) };
					say(self.json, &format!("reading: {}{notes}", plan.reading));
					return self.execute(plan, mcp, rep).await;
				}
				Outcome::Propose(mut plan) => {
					plan.notes.splice(0..0, looked);
					return self.propose(plan, &mut mcp, &rep).await;
				}
				Outcome::Ask(mut q) => {
					q.notes.splice(0..0, looked);
					return self.ask(q);
				}
				Outcome::Near { said, near, notes } => {
					let names: Vec<String> = near.iter().filter_map(|n| rep.op(n)).map(|o| o.name.clone()).collect();
					return Ok(Reply::new(
						Code::Usage,
						json!({"kind": "near", "said": said, "near": names, "note": notes.join("; "), "notes": notes}),
						format!("nothing here matches {said:?} by words or spelling; {}.\nnear: {}", notes.join("; "), names.join(", ")),
					));
				}
			}
		}
		Err(ClflError::usage("the words needed more lookups than the lens has").next("say it with the values as key=value"))
	}

	/// Run a lens lookup read, through the guard and the runner like any read, and see which of its
	/// rows the words name. A read that cannot run leaves the key to the question, with the reason.
	async fn look(&mut self, p: &Pending, input: &Input, mcp: &mut McpClient, rep: &Repertoire) -> Looked {
		let (Some(read), Some(op)) = (rep.op(&p.read), rep.op(&p.op)) else { return Looked::Failed(format!("the read that finds {} is gone", p.key)) };
		let l = &p.lookup;
		let rplan = Plan::one(&format!("find {} for {}", p.key, input.raw), read, p.read_args.clone(), rep, vec![]);
		let line = plan::step_line(&rplan.steps[0]);
		let grant = auth::grant(&self.st).ok().flatten().unwrap_or(auth::Grant { scopes: BTreeSet::new(), expires_at: 0 });
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		let failed = |why: String| Looked::Failed(format!("could not read {} to find {}: {why}", read.name, p.key));
		let checked = match guard::check(rplan, rep, &grant, &esc) {
			Ok(c) => c,
			Err(pr) => return failed(pr.iter().map(Problem::text).collect::<Vec<_>>().join("; ")),
		};
		say(self.json, &format!("reading: {line} to find {}", p.key));
		let value = match runner::run(checked, mcp, rep, self.lens.as_ref(), &self.st).await {
			Ok((_, obs)) => match obs.last() {
				Some(Observation::Ok { value, .. }) => value.clone(),
				Some(Observation::MissingScope { scope, .. }) => {
					let _ = self.learn(&read.id, scope);
					return failed(format!("needs {scope}"));
				}
				o => return failed(format!("{o:?}")),
			},
			Err(e) => return failed(e.message),
		};
		let _ = Seen::load(&self.st).remember(&self.st, read, &value);
		let rows = resolve::rows(&value);
		let kind = resolve::kind_of(read).replace('_', " ");
		let picked = match resolve::pick(l, &rows, &p.words) {
			// a write never runs once per row: the rows become the choices
			Picked::Each { rows, words } if op.effect.writes() => Picked::Ask { rows, why: format!("your words name none of them{}", if words.is_empty() { String::new() } else { format!(" ({})", words.join(" ")) }) },
			x => x,
		};
		match picked {
			Picked::One { row, how } => match row.get(&l.value) {
				Some(v) => {
					let note = format!("{}={} from a read of {}: {how}, against the {kind}s the server listed", p.key, show_value(v), read.name);
					Looked::Fill(Arg { value: v.clone(), from: Provenance::Lookup { read: read.name.clone(), how } }, note)
				}
				None => failed(format!("its row has no {}", l.value)),
			},
			Picked::Each { rows, words } => Looked::Each(rows, words),
			Picked::Ask { rows, why } => {
				const MAX: usize = 10;
				let mut choices: Vec<(String, Then)> = rows
					.iter()
					.take(MAX)
					.filter_map(|r| {
						let v = show_value(r.get(&l.value)?);
						let shown: Vec<String> = l.show.iter().filter_map(|f| r.get(f)).map(show_value).collect();
						Some((format!("{}={v}  ({})", p.key, shown.join(" ")), Then::Say { op: p.op.clone(), words: vec![format!("{}={v}", p.key)] }))
					})
					.collect();
				choices.push(("something else (say it in other words)".into(), Then::Other));
				let found = match rows.len() {
					0 => format!("{} found no {kind}s", read.name),
					n if n > MAX => format!("{} found {n} {kind}s ({why}); the first {MAX}", read.name),
					n => format!("{} found {n} {kind}s ({why})", read.name),
				};
				let mut notes = p.notes.clone();
				notes.push(format!("next: clfl {} {}=<value>", input.words.join(" "), p.key));
				Looked::Ask(Question {
					id: format!("q{}", store::random_hex(2)),
					said: input.words.clone(),
					text: format!("{} needs {}; {found}:", op.name, p.key),
					choices: choices.into_iter().enumerate().map(|(i, (text, then))| admit::Choice { n: i + 1, text, then }).collect(),
					notes,
				})
			}
		}
	}

	/// A read with its key left open, once per row of the lookup (every zone), a few at a time, and
	/// the rows of all of them in one table, labelled by the row they came from. Reads only.
	async fn each(&mut self, p: &Pending, rows: Vec<serde_json::Map<String, Value>>, words: Vec<String>, mut notes: Vec<String>, mcp: McpClient, rep: &Repertoire) -> Result<Reply, ClflError> {
		let op = rep.op(&p.op).ok_or_else(|| ClflError::usage("the operation is gone"))?;
		let read = rep.op(&p.read).map(|o| o.name.clone()).unwrap_or_default();
		let l = &p.lookup;
		let label = l.by.first().cloned().unwrap_or_else(|| l.value.clone());
		let col = p.key.trim_end_matches("_id").to_string();
		let kind_one = col.replace('_', " ");
		let grant = auth::grant(&self.st)?.unwrap_or(auth::Grant { scopes: BTreeSet::new(), expires_at: 0 });
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		let mut checked = Vec::new();
		let mut labels = Vec::new();
		for r in &rows {
			let Some(v) = l.each_value.as_ref().and_then(|f| r.get(f)).or_else(|| r.get(&l.value)) else { continue };
			let mut args = p.args.clone();
			args.insert(p.key.clone(), Arg { value: v.clone(), from: Provenance::Lookup { read: read.clone(), how: "every one".into() } });
			let plan = Plan::one(&format!("{} in each {kind_one}", op.name), op, args, rep, vec![]);
			match guard::check(plan.clone(), rep, &grant, &esc) {
				Ok(c) => checked.push(c),
				Err(pr) => {
					if let Some(Problem::NeedsScope { scopes }) = pr.iter().find(|x| matches!(x, Problem::NeedsScope { .. })) {
						return match self.consent(scopes.clone(), &plan, &grant).await? {
							Consented::Stop(r) => Ok(r),
							Consented::Retry => Err(ClflError::new(Code::Done, "granted", "granted").next("say it again")),
						};
					}
					return Ok(self.refuse_plan(&plan, rep, pr));
				}
			}
			labels.push(r.get(&label).map(show_value).unwrap_or_else(|| show_value(v)));
		}
		let n = checked.len();
		let kind = col.replace('_', " ");
		say(self.json, &format!("reading: {} in each of {n} {kind}s, {EACH_WIDTH} at a time", op.name));
		let done = runner::run_each(checked, &mcp, rep, self.lens.as_ref(), EACH_WIDTH).await?;
		let mut out: Vec<serde_json::Map<String, Value>> = Vec::new();
		let mut unread: Vec<String> = Vec::new();
		let mut scope_gap: Option<(String, Plan)> = None;
		for ((plan, o), name) in done.into_iter().zip(labels.iter()) {
			match o {
				Observation::Ok { value, .. } => {
					for r in resolve::rows(&value) {
						let mut m = serde_json::Map::new();
						m.insert(col.clone(), json!(name));
						m.extend(r);
						out.push(m);
					}
				}
				Observation::MissingScope { scope, .. } => {
					self.learn(&plan.steps[0].op, &scope)?;
					unread.push(format!("{name} (needs {scope})"));
					scope_gap.get_or_insert((scope, plan));
				}
				Observation::Other { raw, .. } | Observation::KnownNames { raw, .. } => unread.push(format!("{name} ({})", raw.chars().take(120).collect::<String>())),
				o => unread.push(format!("{name} ({o:?})")),
			}
		}
		// nothing read because the login lacks the scope: the way forward is the consent for it
		if n > 0 && unread.len() == n
			&& let Some((scope, plan)) = scope_gap {
				return match self.consent(BTreeSet::from([scope]), &plan, &grant).await? {
					Consented::Stop(r) => Ok(r),
					Consented::Retry => Err(ClflError::new(Code::Done, "granted", "granted").next("say it again")),
				};
			}
		let total = out.len();
		notes.push(format!("no {kind} named, so {} ran in each of the {n} {kind}s {read} listed", op.name));
		let (out, used, unused) = render::narrow_rows(out, &words);
		if !used.is_empty() {
			notes.push(format!("{} of {total} rows: those holding {}", out.len(), used.join(" and ")));
		}
		if !unused.is_empty() {
			notes.push(format!("did not use: {}", unused.join(" ")));
		}
		if !unread.is_empty() {
			notes.push(format!("not read in {} of {n}: {}", unread.len(), unread.join(", ")));
		}
		let value = json!({ "result": out });
		let (shown, left_out) = if self.o.full { (value.clone(), None) } else { render::compact(&value, render::ROWS_BUDGET) };
		notes.extend(left_out);
		let args = Value::Object(p.args.iter().map(|(k, a)| (k.clone(), a.value.clone())).collect());
		let human = format!("{}\n({})", render::table(&shown), notes.join("; "));
		Ok(Reply::new(
			Code::Done,
			json!({"kind": "result", "op": op.name, "args": args, "each": {"key": p.key, "read": read, "count": n, "in": labels, "unread": unread, "narrowed": used}, "notes": notes, "value": shown}),
			human,
		))
	}

	fn ask(&self, q: Question) -> Result<Reply, ClflError> {
		store::write_json(&self.st.state.join("questions").join(format!("{}.json", q.id)), &q)?;
		let choices: Vec<Value> = q.choices.iter().map(|c| json!({"n": c.n, "text": c.text})).collect();
		let mut human = vec![q.text.clone()];
		human.extend(q.choices.iter().map(|c| format!("  {}  {}", c.n, c.text)));
		human.extend(q.notes.iter().map(|n| format!("  ({n})")));
		human.push(format!("answer: clfl answer {} <n>", q.id));
		Ok(Reply::new(Code::Question, json!({"kind": "question", "id": q.id, "text": q.text, "choices": choices, "notes": q.notes, "next": format!("clfl answer {} <n>", q.id)}), human.join("\n")))
	}

	/// Read the prior state a write will change, through the guard and the runner, and derive the
	/// undo from it. Not on a dry run: a dry run sends nothing at all.
	async fn derive_undo(&mut self, plan: &mut Plan, mcp: &mut McpClient, rep: &Repertoire) {
		let Some(op) = rep.op(&plan.steps[0].op) else { return };
		if plan.steps.len() != 1 || !op.effect.writes() {
			return;
		}
		let Some(read) = plan::related_read(op, &plan.steps[0].args, rep) else {
			plan.undo_note = Some("no read on this server shows the prior state, so there is no undo".into());
			return;
		};
		let rprops = read.input.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
		let args: BTreeMap<String, Arg> = plan.steps[0].args.iter().filter(|(k, _)| rprops.contains_key(*k)).map(|(k, a)| (k.clone(), a.clone())).collect();
		let rplan = Plan::one(&format!("prior state for {}", plan.id), read, args, rep, vec![]);
		let grant = auth::grant(&self.st).ok().flatten().unwrap_or(auth::Grant { scopes: BTreeSet::new(), expires_at: 0 });
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		let checked = match guard::check(rplan, rep, &grant, &esc) {
			Ok(c) => c,
			Err(p) => {
				plan.undo_note = Some(format!("could not read the prior state ({})", p.iter().map(Problem::text).collect::<Vec<_>>().join("; ")));
				return;
			}
		};
		match runner::run(checked, mcp, rep, self.lens.as_ref(), &self.st).await {
			Ok((_, obs)) => match obs.last() {
				Some(Observation::Ok { value, .. }) => match plan::derive_undo(plan, op, value, rep) {
					Ok(u) => plan.undo = Some(Box::new(u)),
					Err(why) => plan.undo_note = Some(why),
				},
				Some(Observation::MissingScope { scope, .. }) => {
					let _ = self.learn(&read.id, scope);
					plan.undo_note = Some(format!("could not read the prior state: needs {scope}"));
				}
				o => plan.undo_note = Some(format!("could not read the prior state: {o:?}")),
			},
			Err(e) => plan.undo_note = Some(format!("could not read the prior state: {}", e.message)),
		}
	}

	async fn propose(&mut self, mut plan: Plan, mcp: &mut McpClient, rep: &Repertoire) -> Result<Reply, ClflError> {
		if !self.o.dry {
			self.derive_undo(&mut plan, mcp, rep).await;
		}
		// the guard's verdict is part of what a dry run shows
		let grant = auth::grant(&self.st)?.unwrap_or(auth::Grant { scopes: BTreeSet::new(), expires_at: 0 });
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		let problems = guard::check(plan.clone(), rep, &grant, &esc).err().unwrap_or_default();
		if problems.is_empty() {
			plan.state = PlanState::Checked;
		}
		plan.event(if self.o.dry { "proposed (dry: nothing sent)" } else { "proposed" });
		plan.save(&self.st)?;
		let _ = history::set_last(&self.st, &Last { phrase: history::phrase(&plan.said.split_whitespace().map(String::from).collect::<Vec<_>>()), op: plan.steps[0].op.clone(), name: plan.steps[0].name.clone() });
		let text = self.plan_text(&plan, rep, &grant, &problems);
		let obj = self.plan_json(&plan, rep, &grant, &problems);
		if self.o.dry || self.json || !render::stdin_tty() {
			return Ok(Reply::new(Code::Proposed, obj, format!("{text}\nrun it: clfl run {} yes", plan.id)));
		}
		say(false, &text);
		if render::is_yes(&render::prompt("run it? [y/N]")) {
			let (mcp2, rep2) = self.connect().await?;
			return self.execute(plan, mcp2, rep2).await;
		}
		Ok(Reply::new(Code::Proposed, obj, format!("not run. later: clfl run {} yes", plan.id)))
	}

	fn needs(&self, plan: &Plan, rep: &Repertoire) -> BTreeSet<Scope> {
		plan.steps.iter().filter_map(|s| rep.op(&s.op)).flat_map(|o| o.needs.clone().unwrap_or_default()).collect()
	}

	fn plan_text(&self, plan: &Plan, rep: &Repertoire, grant: &auth::Grant, problems: &[Problem]) -> String {
		let kind = if plan.writes() { "write" } else { "read" };
		let mut l = vec![format!("plan {}  ({kind}: proposed, not run{})", plan.id, if self.o.dry { ", dry: nothing sent" } else { "" })];
		for s in &plan.steps {
			l.push(format!("  {}", plan::step_line(s)));
		}
		if !plan.notes.is_empty() {
			l.push(format!("  from: {}", plan.notes.join("; ")));
		}
		let needs = self.needs(plan, rep);
		if !needs.is_empty() {
			let missing: BTreeSet<Scope> = needs.difference(&grant.scopes).cloned().collect();
			let how = match (missing.is_empty(), plan.writes()) {
				(true, true) => " (standing: your login holds it)".to_string(),
				(true, false) => String::new(),
				(false, true) => " - one click in the browser, for this plan only".to_string(),
				(false, false) => format!(" (you have {})", scopes_line(&grant.scopes)),
			};
			l.push(format!("  needs: {}{how}", scopes_line(&needs)));
		}
		for p in problems.iter().filter(|p| !matches!(p, Problem::NeedsScope { .. })) {
			l.push(format!("  problem: {}", p.text()));
		}
		match (&plan.undo, &plan.undo_note) {
			(Some(u), _) => l.push(format!("  undo:  clfl run {} undo  ({})", plan.id, plan::step_line(&u.steps[0]))),
			(None, Some(n)) => l.push(format!("  undo:  none ({n})")),
			(None, None) if self.o.dry => l.push("  undo:  not derived on a dry run (it would need a read)".into()),
			_ => {}
		}
		l.join("\n")
	}

	fn plan_json(&self, plan: &Plan, rep: &Repertoire, grant: &auth::Grant, problems: &[Problem]) -> Value {
		json!({
			"kind": "plan", "id": plan.id, "writes": plan.writes(), "op": plan.steps[0].name, "args": plan.steps[0].args_json(),
			"dry": self.o.dry, "notes": plan.notes, "reading": plan.reading, "steps": plan.steps,
			"needs": self.needs(plan, rep), "granted": grant.scopes, "problems": problems,
			"undo": plan.undo.as_ref().map(|u| json!({"id": u.id, "reading": u.reading, "next": format!("clfl run {} undo yes", plan.id)})),
			"undo_note": plan.undo_note, "next": format!("clfl run {} yes", plan.id),
		})
	}

	/// Guard, consent when a scope is missing, run, and report. Consent rounds are bounded.
	async fn execute(&mut self, mut plan: Plan, mut mcp: McpClient, mut rep: Repertoire) -> Result<Reply, ClflError> {
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		let mut retried = false;
		// decision 0012: a write the login does not cover runs only on a plan grant, the server's
		// consent click for exactly its scopes. A `yes` does not stand in for that click.
		if plan.writes() {
			let grant = auth::grant(&self.st)?.ok_or_else(|| ClflError::new(Code::NeedsConsent, "not_logged_in", "not logged in").next("clfl login"))?;
			let needs = self.needs(&plan, &rep);
			if !needs.is_subset(&grant.scopes) {
				return match self.click(plan.clone(), &rep, needs, None).await {
					// the scope list a write's scope was derived from is cached; the server has since
					// renamed it. Read the list again and derive once more.
					Err(e) if e.kind == "unknown_scope" => {
						let _ = std::fs::remove_file(self.st.cache_file("meta"));
						let (_, rep) = self.connect().await?;
						let needs = self.needs(&plan, &rep);
						self.click(plan, &rep, needs, None).await
					}
					r => r,
				};
			}
		}
		for _round in 0..3 {
			let grant = auth::grant(&self.st)?.ok_or_else(|| ClflError::new(Code::NeedsConsent, "not_logged_in", "not logged in").next("clfl login"))?;
			let checked = match guard::check(plan.clone(), &rep, &grant, &esc) {
				Ok(c) => c,
				Err(problems) => {
					if let Some(Problem::NeedsScope { scopes }) = problems.iter().find(|p| matches!(p, Problem::NeedsScope { .. }))
						&& problems.len() == 1 {
							// a scope some write is known to need never enters the login by derivation
							if plan.writes() || scopes.iter().any(|s| rep.write_capable(s)) {
								let needs = self.needs(&plan, &rep);
								return self.click(plan, &rep, needs, None).await;
							}
							match self.consent(scopes.clone(), &plan, &grant).await? {
								Consented::Retry => {
									(mcp, rep) = self.connect().await?;
									continue;
								}
								Consented::Stop(r) => return Ok(r),
							}
						}
					return Ok(self.refuse_plan(&plan, &rep, problems));
				}
			};
			let (done, obs) = runner::run(checked, &mut mcp, &rep, self.lens.as_ref(), &self.st).await?;
			let op = rep.op(&done.steps[0].op).cloned();
			match obs.last() {
				Some(Observation::Ok { value, .. }) => {
					if let (Some(op), false) = (&op, done.writes()) {
						let mut seen = Seen::load(&self.st);
						seen.remember(&self.st, op, value)?;
						let _ = history::set_last(&self.st, &Last { phrase: history::phrase(&done.said.split_whitespace().map(String::from).collect::<Vec<_>>()), op: op.id.clone(), name: op.name.clone() });
					}
					let name = done.steps[0].name.clone();
					// value words the reading did not take narrow the rows ("dns records z.pt www.z.pt")
					let args = done.steps[0].args_json();
					let taken: Vec<String> = args.as_object().map(|o| o.values().filter_map(|x| x.as_str().map(str::to_lowercase)).collect()).unwrap_or_default();
					let rest: Vec<String> = done.said.split_whitespace().filter(|w| w.contains('.') && !taken.contains(&w.to_lowercase())).map(String::from).collect();
					let (value, narrowed) = if done.writes() { (value.clone(), None) } else { render::narrow(value, &rest) };
					let value = &value;
					let (shown, left_out) = if done.writes() || self.o.full { (value.clone(), None) } else { render::compact(value, render::ROWS_BUDGET) };
					let mut human = if done.writes() { format!("ran {}: {}", done.id, pyjson(value)) } else { render::table(&shown) };
					let mut notes = done.notes.clone();
					notes.extend(narrowed);
					notes.extend(left_out);
					let mut obj = json!({"kind": "result", "plan": done.id, "op": name, "args": done.steps[0].args_json(), "notes": notes, "reading": done.reading, "value": shown,
						"undo": done.undo.as_ref().map(|_| format!("clfl run {} undo yes", done.id))});
					if done.writes() {
						let until = auth::current(&self.st)?.and_then(|c| c.until);
						let needs = self.needs(&done, &rep);
						obj["approval"] = json!({"by": "standing", "scopes": needs, "until": until});
						human.push_str(&format!("\nran on your standing login ({}; {})", scopes_line(&needs), until_text(until)));
					}
					return Ok(Reply::new(Code::Done, obj, human));
				}
				Some(Observation::MissingScope { step, scope, .. }) => {
					self.learn(&done.steps[*step].op, scope)?;
					if done.writes() || rep.write_capable(scope) {
						let mut needs = self.needs(&plan, &rep);
						needs.insert(scope.clone());
						return self.click(plan, &rep, needs, None).await;
					}
					match self.consent(BTreeSet::from([scope.clone()]), &plan, &grant).await? {
						Consented::Retry => {
							(mcp, rep) = self.connect().await?;
							continue;
						}
						Consented::Stop(r) => return Ok(r),
					}
				}
				Some(Observation::NoOauthScope { .. }) => {
					return Err(ClflError::new(Code::Refused, "no_oauth_scope", "the server says no OAuth scope covers this endpoint, so no login can do it; clfl does not mint API tokens (decision 0004)")
						.with("plan", json!(done.id)));
				}
				Some(Observation::InvalidField { field, msg, .. }) => {
					return Err(ClflError::new(Code::Refused, "invalid_field", format!("the server refused field {field}: {msg}")).with("plan", json!(done.id)).next("say it again with that field fixed"));
				}
				Some(Observation::UnknownPath { .. }) => {
					return Err(ClflError::new(Code::Refused, "unknown_path", "the server does not know that path").with("plan", json!(done.id)).next("clfl tools"));
				}
				Some(Observation::KnownNames { kind, names, raw, .. }) => {
					// the server named what it does know: keep it, so the next typo reads on form, and
					// read this read's own typed value against it once (open.md #18)
					let mut seen = Seen::load(&self.st);
					seen.learn(&self.st, kind, names)?;
					if !retried && resolve::reread(&mut plan, kind, names) {
						retried = true;
						say(self.json, &format!("reading: {}  ({})", plan.reading, plan.notes.last().cloned().unwrap_or_default()));
						continue;
					}
					return Err(ClflError::new(Code::Refused, "refused", format!("refused by the server: {raw}")).with("plan", json!(done.id)).next(format!("clfl show {}", done.id)));
				}
				Some(Observation::Other { raw, .. }) => {
					return Err(ClflError::new(Code::Refused, "refused", format!("refused by the server: {raw}")).with("plan", json!(done.id)).next(format!("clfl show {}", done.id)));
				}
				None => return Err(ClflError::usage("the plan has no steps")),
			}
		}
		Err(ClflError::new(Code::NeedsConsent, "consent_loop", "the server kept asking for more scopes; stopped after three consents").with("plan", json!(plan.id)))
	}

	fn refuse_plan(&self, plan: &Plan, rep: &Repertoire, problems: Vec<Problem>) -> Reply {
		let stale = plan.repertoire != rep.fingerprint && problems.iter().any(|p| matches!(p, Problem::Stale { .. } | Problem::Schema { .. }));
		let (code, kind, why) = if stale {
			(Code::Usage, "stale_plan", format!("plan {} no longer fits the server (it changed since the plan was made)", plan.id))
		} else if let Some(Problem::Escalating { scope }) = problems.iter().find(|p| matches!(p, Problem::Escalating { .. })) {
			(Code::Refused, "escalating_scope", format!("this needs {scope}, which lets clfl create API tokens with any permission you have; clfl never asks for it on its own. Say it yourself: clfl login {scope}"))
		} else {
			(Code::Usage, "invalid_plan", format!("plan {} does not pass the guard", plan.id))
		};
		let texts: Vec<String> = problems.iter().map(Problem::text).collect();
		Reply::new(
			code,
			json!({"kind": "error", "code": kind, "id": plan.id, "op": plan.steps[0].name, "problem": texts, "problems": problems, "next": "say it again; clfl makes a new plan against the server as it is now"}),
			format!("{why}:\n  {}\nnext: say it again", texts.join("\n  ")),
		)
	}

	/// A missing scope becomes a consent for exactly it on top of what is granted: one key on a
	/// terminal with a browser, a consent reply with a pending id for an agent.
	async fn consent(&mut self, missing: BTreeSet<Scope>, plan: &Plan, grant: &auth::Grant) -> Result<Consented, ClflError> {
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		if let Some(s) = missing.iter().find(|s| esc.contains(*s)) {
			return Ok(Consented::Stop(self.refuse_plan(plan, &Repertoire { server: String::new(), fingerprint: plan.repertoire.clone(), ops: vec![], scopes_supported: BTreeSet::new(), changed: None }, vec![Problem::Escalating { scope: s.clone() }])));
		}
		let ms = scopes_line(&missing);
		let mut notes = Vec::new();
		let interactive = render::stdin_tty() && render::stdout_tty() && !self.o.json && auth::can_open_browser();
		if interactive {
			say(false, &format!("needs: {ms} (you have {})", scopes_line(&grant.scopes)));
			let a = render::prompt(&format!("open the browser to grant {ms}? [Y/n]"));
			if !(a.is_empty() || render::is_yes(&a)) {
				return Ok(Consented::Stop(Reply::new(Code::NeedsConsent, json!({"kind": "error", "code": "consent_declined", "plan": plan.id}), "not granted; nothing ran")));
			}
			let sayf = |l: &str| say(false, l);
			auth::ensure(&missing, Consent::Browser { show: None }, Holding::Login { for_secs: None }, &self.st, &sayf, &mut notes).await?;
			say(false, &format!("granted {ms}."));
			return Ok(Consented::Retry);
		}
		match auth::ensure(&missing, Consent::Pending { plan: Some(plan.id.clone()) }, Holding::Login { for_secs: None }, &self.st, &|_| {}, &mut notes).await? {
			Ensured::Pending { url, pending, asking } => Ok(Consented::Stop(Reply::new(
				Code::NeedsConsent,
				json!({"kind": "consent", "url": url, "pending": pending, "missingScope": missing.iter().next(), "missing": missing, "granted": grant.scopes, "asking": asking,
					"plan": plan.id, "next": format!("open url, then: clfl login finish=<redirect url>; then clfl run {} yes", plan.id)}),
				format!("needs: {ms} (you have {})\nopen: {url}\nthen: clfl login finish=<address you land on>\nthen: clfl run {} yes", scopes_line(&grant.scopes), plan.id),
			))),
			Ensured::Login(..) | Ensured::Plan(_) => Ok(Consented::Retry),
		}
	}

	async fn run_saved(&mut self, id: &str) -> Result<Reply, ClflError> {
		let saved = Plan::load(&self.st, id)?;
		let plan = if self.o.undo {
			match saved.undo.clone() {
				Some(u) => *u,
				None => return Err(ClflError::new(Code::Usage, "no_undo", format!("plan {id} has no undo: {}", saved.undo_note.clone().unwrap_or_else(|| "none was derived".into())))),
			}
		} else {
			saved
		};
		if matches!(plan.state, PlanState::Done) {
			return Err(ClflError::new(Code::Usage, "already_ran", format!("plan {} already ran", plan.id)).next("say it again for a new plan"));
		}
		self.run_ref = Some(format!("{id}{}", if self.o.undo { " undo" } else { "" }));
		// the second step of a plan grant: the address the person's click landed on
		if let Some(f) = self.o.finish.clone() {
			let (_, rep) = self.connect().await?;
			let needs = self.needs(&plan, &rep);
			return self.click(plan, &rep, needs, Some(f)).await;
		}
		if !self.o.yes {
			if !render::stdin_tty() || self.json {
				return Ok(Reply::new(Code::Proposed, json!({"kind": "error", "code": "needs_yes", "plan": plan.id, "next": format!("clfl run {id}{} yes", if self.o.undo { " undo" } else { "" })}), format!("say: clfl run {id} yes")));
			}
			for s in &plan.steps {
				say(false, &format!("  {}", plan::step_line(s)));
			}
			if !render::is_yes(&render::prompt("run it? [y/N]")) {
				return Ok(Reply::new(Code::Proposed, json!({"kind": "plan", "id": plan.id, "next": format!("clfl run {id} yes")}), format!("not run. later: clfl run {id} yes")));
			}
		}
		let (mcp, rep) = self.connect().await?;
		self.execute(plan, mcp, rep).await
	}

	/// A plan grant: the server's consent for exactly `scopes`, bound to this plan and its digest.
	/// The tokens stay in this process, run this plan only, and are revoked when it ends.
	async fn click(&mut self, plan: Plan, rep: &Repertoire, scopes: BTreeSet<Scope>, finish: Option<String>) -> Result<Reply, ClflError> {
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		if let Some(s) = scopes.iter().find(|s| esc.contains(*s)) {
			return Ok(self.refuse_plan(&plan, rep, vec![Problem::Escalating { scope: s.clone() }]));
		}
		let bound = Bound { plan: plan.id.clone(), digest: plan.digest() };
		let run_ref = self.run_ref.clone().unwrap_or_else(|| plan.id.clone());
		let terminal = render::stdin_tty() && render::stdout_tty() && !self.json;
		let how = match finish {
			Some(f) => Consent::Finish { redirect: f },
			None if !self.o.headless && auth::can_open_browser() => {
				// the person sees clfl's plan before the server's page when no terminal showed it
				let grant = auth::grant(&self.st)?.unwrap_or(auth::Grant { scopes: BTreeSet::new(), expires_at: 0 });
				say(self.json, &format!("needs: {} - one click in the browser, for this plan only", scopes_line(&scopes)));
				Consent::Browser { show: (!terminal).then(|| self.plan_text(&plan, rep, &grant, &[])) }
			}
			None => Consent::Pending { plan: Some(plan.id.clone()) },
		};
		let mut notes = Vec::new();
		let json = self.json;
		let sayf = move |l: &str| say(json, l);
		match auth::ensure(&scopes, how, Holding::Plan(bound), &self.st, &sayf, &mut notes).await? {
			Ensured::Plan(g) => self.run_held(plan, rep, g).await,
			Ensured::Pending { url, pending, asking } => {
				let ms = scopes_line(&scopes);
				Ok(Reply::new(
					Code::NeedsConsent,
					json!({"kind": "consent", "plan": plan.id, "url": url, "pending": pending, "asking": asking, "missing": scopes, "missingScope": scopes.iter().next(),
						"approval": {"by": "click", "who": "the account owner", "scopes": scopes}, "notes": notes,
						"next": format!("show the person the plan and this url; only their click runs it. After they click Authorize: clfl run {run_ref} finish=<the address they land on>")}),
					format!("plan {} needs {ms}, for this plan only: the account owner clicks Authorize on the server's page\nopen: {url}\nthen: clfl run {run_ref} finish=<the address you land on>", plan.id),
				))
			}
			Ensured::Login(..) => unreachable!("a plan consent never returns a login"),
		}
	}

	/// Run a plan on its own grant, then give the grant back, whatever happened.
	async fn run_held(&mut self, plan: Plan, rep: &Repertoire, g: auth::PlanGrant) -> Result<Reply, ClflError> {
		let scopes = g.scopes();
		let esc = self.lens.as_ref().map(|l| l.escalating.clone()).unwrap_or_default();
		let held = auth::Grant { scopes: scopes.clone(), expires_at: 0 };
		let mut mcp = McpClient::new(&self.st.server(), g.access(), None);
		let ran = match guard::check(plan.clone(), rep, &held, &esc) {
			Err(problems) => Err(self.refuse_plan(&plan, rep, problems)),
			Ok(c) => Ok(runner::run(c, &mut mcp, rep, self.lens.as_ref(), &self.st).await),
		};
		let revoked = auth::release(g).await;
		let mut r = match ran {
			Err(r) => r,
			Ok(Err(e)) => Reply::new(e.code, e.json(), e.human()),
			Ok(Ok((done, obs))) => match obs.last() {
				Some(Observation::Ok { value, .. }) => Reply::new(
					Code::Done,
					json!({"kind": "result", "plan": done.id, "op": done.steps[0].name, "args": done.steps[0].args_json(), "notes": done.notes, "reading": done.reading, "value": value,
						"undo": done.undo.as_ref().map(|_| format!("clfl run {} undo yes", done.id))}),
					format!("ran {}: {}", done.id, pyjson(value)),
				),
				Some(Observation::MissingScope { step, scope, .. }) => {
					self.learn(&done.steps[*step].op, scope)?;
					let next = format!("clfl run {} yes", self.run_ref.clone().unwrap_or_else(|| done.id.clone()));
					Reply::new(
						Code::NeedsConsent,
						json!({"kind": "error", "code": "missing_scope", "plan": done.id, "missingScope": scope, "next": next}),
						format!("the server also wants {scope} for this; nothing ran. Ask again for a click that covers it: {next}"),
					)
				}
				Some(o) => {
					let raw = serde_json::to_value(o).unwrap_or_default();
					Reply::new(Code::Refused, json!({"kind": "error", "code": "refused", "plan": done.id, "observed": raw, "next": format!("clfl show {}", done.id)}), format!("refused by the server: {}", pyjson(&raw)))
				}
				None => Reply::new(Code::Usage, json!({"kind": "error", "code": "no_steps"}), "the plan has no steps"),
			},
		};
		if let Some(obj) = r.json.as_object_mut() {
			obj.insert("approval".into(), json!({"by": "click", "scopes": scopes, "revoked": revoked}));
		}
		r.human.push_str(&format!(
			"\ngave back {} ({})",
			scopes_line(&scopes),
			if revoked { "revoked at the server" } else { "the server did not confirm the revoke; the grant ends when its token expires" }
		));
		Ok(r)
	}

	fn show(&self, id: &str) -> Result<Reply, ClflError> {
		let p = Plan::load(&self.st, id)?;
		let human = format!(
			"plan {}  ({:?})\n  said: {}\n{}\n  from: {}\n  log: {}",
			p.id,
			p.state,
			p.said,
			p.steps.iter().map(|s| format!("  {}  [{}]", plan::step_line(s), s.args.iter().map(|(k, a)| format!("{k}: {}", prov(&a.from))).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join("\n"),
			if p.notes.is_empty() { "-".into() } else { p.notes.join("; ") },
			p.log.iter().map(|e| e.event.clone()).collect::<Vec<_>>().join(", ")
		);
		Ok(Reply::new(Code::Done, serde_json::to_value(&p).expect("json"), human))
	}

	async fn answer(&mut self, qid: &str, n: usize) -> Result<Reply, ClflError> {
		if !qid.chars().all(|c| c.is_ascii_alphanumeric()) {
			return Err(ClflError::usage(format!("{qid} is not a question id")));
		}
		let q: Question = store::read_json(&self.st.state.join("questions").join(format!("{qid}.json"))).ok_or_else(|| ClflError::new(Code::Usage, "no_question", format!("there is no question {qid}")))?;
		let c = q.choices.iter().find(|c| c.n == n).ok_or_else(|| ClflError::usage(format!("{qid} has choices 1 to {}", q.choices.len())).next(format!("clfl answer {qid} 1")))?;
		let mut steer = Steer::default();
		match &c.then {
			// choosing is an act: the phrase now means this op next time
			Then::Op(id) => {
				History::open(&self.st).correct(&history::phrase(&q.said), id)?;
				steer.chosen = Some(id.clone());
			}
			Then::Key { from, to } => {
				steer.renames.insert(from.clone(), to.clone());
			}
			Then::Say { op, words } => {
				steer.chosen = Some(op.clone());
				let said = q.said.iter().chain(words).cloned().collect();
				return self.intent(said, steer).await;
			}
			Then::Other => return Err(ClflError::usage("say it in other words").next("clfl <what you want done>")),
		}
		self.intent(q.said.clone(), steer).await
	}

	async fn no(&mut self, words: Vec<String>) -> Result<Reply, ClflError> {
		let last = history::last(&self.st).ok_or_else(|| ClflError::usage("there is nothing to correct yet"))?;
		let (_, rep) = self.connect().await?;
		let input = Input { raw: words.join(" "), words: words.clone() };
		let hist = History::open(&self.st);
		let seen = Seen::default();
		let off = AnyEngine::None;
		let cx = Context { input: &input, rep: &rep, history: &hist, engine: &off, seen: &seen, chosen: None, renames: BTreeMap::new(), lookups: &[], filled: BTreeMap::new(), no_lookup: BTreeSet::new() };
		let op = match resolve::resolve(cx, &Admission::default()).await? {
			Outcome::RunRead(p) | Outcome::Propose(p) => p.steps[0].op.clone(),
			Outcome::Lookup(p) => p.op.clone(),
			Outcome::Ask(q) => match q.choices.iter().find_map(|c| if let Then::Op(o) = &c.then { Some(o.clone()) } else { None }) {
				Some(o) if q.choices.iter().filter(|c| matches!(c.then, Then::Op(_))).count() == 1 => o,
				_ => return self.ask(q),
			},
			Outcome::Near { near, .. } => {
				let names: Vec<String> = near.iter().filter_map(|n| rep.op(n)).map(|o| o.name.clone()).collect();
				return Err(ClflError::new(Code::Usage, "near", format!("\"{}\" does not name an operation either; near: {}", words.join(" "), names.join(", "))).with("near", json!(names)));
			}
		};
		let name = rep.op(&op).map(|o| o.name.clone()).unwrap_or_default();
		History::open(&self.st).correct(&last.phrase, &op)?;
		Ok(Reply::new(
			Code::Done,
			json!({"kind": "corrected", "said": last.phrase, "was": last.name, "now": name, "next": format!("clfl {}", last.phrase)}),
			format!("noted: \"{}\" now means {name} (was {}). Say it again to run it.", last.phrase, last.name),
		))
	}

	async fn method(&mut self, method: &str, path: &str, rest: Vec<String>) -> Result<Reply, ClflError> {
		guard::safe_path(path).map_err(|p| ClflError::new(Code::Usage, "path_refused", p.text()))?;
		let (mut mcp, rep) = self.connect().await?;
		let hit = rep.ops.iter().find_map(|o| match &o.via {
			Invocation::Lens { method: m, path: t, .. } if m == method => match_template(t, path).map(|a| (o, a)),
			_ => None,
		});
		let Some((op, params)) = hit else {
			let names: Vec<String> = rep.ops.iter().take(5).map(|o| o.name.clone()).collect();
			return Ok(Reply::new(
				Code::Usage,
				json!({"kind": "near", "said": format!("{method} {path}"), "near": names, "note": "no operation on this server has that method and path"}),
				format!("no operation on this server is {method} {path}; see: clfl tools"),
			));
		};
		let mut args: BTreeMap<String, Arg> = params.into_iter().map(|(k, v)| (k, Arg { value: Value::String(v), from: Provenance::Typed })).collect();
		let (mut query, mut body) = (serde_json::Map::new(), serde_json::Map::new());
		for w in &rest {
			if let Some((k, v)) = w.split_once('=') {
				let v = serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.into()));
				if op.effect == Effect::Read { query.insert(k.into(), v) } else { body.insert(k.into(), v) };
			}
		}
		if !query.is_empty() {
			args.insert("query".into(), Arg { value: Value::Object(query), from: Provenance::Typed });
		}
		if !body.is_empty() {
			args.insert("body".into(), Arg { value: Value::Object(body), from: Provenance::Typed });
		}
		let plan = Plan::one(&format!("{method} {path} {}", rest.join(" ")), op, args, &rep, vec!["exact form: no inference".into()]);
		match Admission::default().decide(resolve::StageId::Exact, plan) {
			Outcome::RunRead(p) if !self.o.dry => {
				say(self.json, &format!("reading: {}", p.reading));
				self.execute(p, mcp, rep).await
			}
			Outcome::RunRead(p) | Outcome::Propose(p) => self.propose(p, &mut mcp, &rep).await,
			_ => unreachable!("decide returns run or propose"),
		}
	}
}

fn match_template(t: &str, path: &str) -> Option<Vec<(String, String)>> {
	let (a, b): (Vec<&str>, Vec<&str>) = (t.split('/').collect(), path.split('/').collect());
	if a.len() != b.len() {
		return None;
	}
	let mut out = Vec::new();
	for (x, y) in a.iter().zip(&b) {
		match x.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
			Some(n) => out.push((n.to_string(), y.to_string())),
			None if x == y => {}
			None => return None,
		}
	}
	Some(out)
}

fn prov(p: &Provenance) -> String {
	match p {
		Provenance::Typed => "typed".into(),
		Provenance::Form { said, score } => format!("form {score:.2} from {said:?}"),
		Provenance::History { entry } => format!("history #{entry}"),
		Provenance::Read { step } => format!("read in step {step}"),
		Provenance::Lookup { read, how } => format!("found by {read}: {how}"),
		Provenance::Model { model, said, .. } => format!("model {model} from {said:?}"),
	}
}

fn show_value(v: &Value) -> String {
	v.as_str().map(String::from).unwrap_or_else(|| v.to_string())
}

fn until_text(until: Option<u64>) -> String {
	match until {
		Some(u) => format!("ends in {} min", u.saturating_sub(auth::now()).div_ceil(60)),
		None => "until clfl login narrows it or clfl logout".into(),
	}
}

fn login_reply(st: &Store, g: &auth::Grant, plan: Option<String>, notes: Vec<String>) -> Reply {
	let s = scopes_line(&g.scopes);
	let until = auth::current(st).ok().flatten().and_then(|c| c.until);
	let next = plan.as_ref().map(|p| format!("clfl run {p} yes"));
	let mut human = format!("logged in; scopes: {s}");
	if until.is_some() {
		human.push_str(&format!(" ({})", until_text(until)));
	}
	if let Some(n) = &next {
		human.push_str(&format!("\nnext: {n}"));
	}
	for n in &notes {
		human = format!("{n}\n{human}");
	}
	Reply::new(Code::Done, json!({"kind": "login", "scopes": g.scopes, "expires_in": g.expires_at.saturating_sub(auth::now()), "until": until, "plan": plan, "notes": notes, "next": next}), human)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn templates() {
		assert_eq!(match_template("/zones/{zone_id}/dns_records", "/zones/abc/dns_records").unwrap(), vec![("zone_id".to_string(), "abc".to_string())]);
		assert!(match_template("/zones/{zone_id}", "/zones/abc/dns_records").is_none());
		assert!(match_template("/zones", "/accounts").is_none());
	}
}
