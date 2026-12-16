//! OAuth: metadata discovery, DCR, PKCE S256, `resource`, `state` and `iss` checks, consent by
//! browser (loopback listener raced with a pasted address) or in two steps for agents, refresh
//! under a file lock, and revocation on logout and whenever a login is replaced.

use crate::admit::form_score;
use crate::error::{ClflError, Code};
use crate::mcp::http;
use crate::store::{self, Store};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub type Scope = String;

/// A token or other secret. Debug and Display never show it; only `expose` does, at the one
/// place a header or form field is built.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Secret(String);
impl Secret {
	pub fn new(s: String) -> Secret {
		Secret(s)
	}
	pub fn expose(&self) -> &str {
		&self.0
	}
}
impl fmt::Debug for Secret {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("[redacted]")
	}
}

pub fn now() -> u64 {
	SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Creds {
	pub server: String,
	pub client_id: String,
	pub access: Secret,
	pub refresh: Option<Secret>,
	pub scope: String,
	pub expires_at: u64,
	pub lifetime: u64,
	pub issuer: String,
	pub token_endpoint: String,
	pub revocation_endpoint: Option<String>,
	/// The end of a standing login the person gave (`clfl login dns.write for 2h`).
	#[serde(default)]
	pub until: Option<u64>,
}

impl Creds {
	pub fn scopes(&self) -> BTreeSet<Scope> {
		self.scope.split_whitespace().map(String::from).collect()
	}
	fn expiring(&self) -> bool {
		let margin = (self.lifetime / 5).min(30);
		now() + margin >= self.expires_at
	}
}

#[derive(Debug, Clone, Serialize)]
pub struct Grant {
	pub scopes: BTreeSet<Scope>,
	pub expires_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Meta {
	pub issuer: String,
	pub authorization_endpoint: String,
	pub token_endpoint: String,
	pub registration_endpoint: Option<String>,
	pub revocation_endpoint: Option<String>,
	#[serde(default)]
	pub scopes_supported: Vec<String>,
	#[serde(default)]
	pub authorization_response_iss_parameter_supported: bool,
}

/// What a plan grant's consent is bound to: the plan, and the digest of its steps when the consent
/// began. `finish` refuses when the saved plan no longer has that digest (decision 0012).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Bound {
	pub plan: String,
	pub digest: String,
}

/// The tokens of one plan grant. Held in memory for that plan only and revoked by `release`.
/// Not Serialize and not Clone, so it cannot reach the store or outlive its plan by accident.
pub struct PlanGrant {
	creds: Creds,
}

impl PlanGrant {
	pub fn access(&self) -> Secret {
		self.creds.access.clone()
	}
	pub fn scopes(&self) -> BTreeSet<Scope> {
		self.creds.scopes()
	}
}

/// Where a consent's tokens go: the stored login, or one plan's grant in memory.
pub enum Holding {
	Login { for_secs: Option<u64> },
	Plan(Bound),
}

/// Which OAuth client a plan grant's consent uses. Measured on Cloudflare on 2026-12-06
/// (scripts/probe-consent-repeat.py, decision 0012): the consent page shows on every authorize, also
/// a repeat for the same client, but a second grant to one client ends the first. So a plan grant
/// never uses the login's client (it would end the login), and `Fresh` registers a client per plan,
/// so two plans cannot end each other either. `Reuse` keeps one plan client per redirect; it is
/// sound only with plans serialised, and is here as the switch should DCR ever be rate-limited.
#[allow(dead_code)]
#[derive(PartialEq)]
pub enum PlanClient {
	Fresh,
	Reuse,
}
pub const PLAN_CLIENT: PlanClient = PlanClient::Fresh;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
	id: String,
	server: String,
	client_id: String,
	redirect: String,
	verifier: Secret,
	state: Secret,
	scopes: Vec<Scope>,
	meta: Meta,
	/// A hint for the reply after a read's consent: the plan to run again.
	plan: Option<String>,
	/// Set for a plan grant: its tokens never go to the store.
	#[serde(default)]
	bound: Option<Bound>,
	/// A standing login's length, from `for <time>`; the end is counted from the finish.
	#[serde(default)]
	for_secs: Option<u64>,
	created: u64,
}

const PENDING_TTL: u64 = 300;

fn origin(u: &str) -> Result<String, ClflError> {
	let p = url::Url::parse(u).map_err(|e| ClflError::usage(format!("not a URL: {u} ({e})")))?;
	Ok(p.origin().ascii_serialization())
}

async fn get_json(url: &str) -> Result<Value, ClflError> {
	let r = http().get(url).send().await?;
	if !r.status().is_success() {
		return Err(ClflError::new(Code::Network, "http", format!("{url} answered HTTP {}", r.status().as_u16())));
	}
	Ok(r.json().await?)
}

/// OAuth metadata for the MCP server: protected-resource metadata first (it names the
/// authorization server), then the authorization server's own document.
pub async fn metadata(server: &str) -> Result<Meta, ClflError> {
	let o = origin(server)?;
	let mut as_origin = o.clone();
	if let Ok(pr) = get_json(&format!("{o}/.well-known/oauth-protected-resource")).await
		&& let Some(a) = pr.get("authorization_servers").and_then(|a| a.get(0)).and_then(Value::as_str) {
			as_origin = a.trim_end_matches('/').to_string();
		}
	let v = get_json(&format!("{as_origin}/.well-known/oauth-authorization-server")).await?;
	serde_json::from_value(v).map_err(|e| ClflError::new(Code::Network, "metadata", format!("OAuth metadata of {server} is not usable: {e}")))
}

fn b64(b: &[u8]) -> String {
	base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

pub fn pkce_challenge(verifier: &str) -> String {
	b64(&Sha256::digest(verifier.as_bytes()))
}

fn ct_eq(a: &str, b: &str) -> bool {
	let (a, b) = (a.as_bytes(), b.as_bytes());
	a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn current(st: &Store) -> Result<Option<Creds>, ClflError> {
	Ok(store::read_secret_json::<Creds>(&st.creds_path())?.filter(|c| c.server == st.server()))
}

fn not_logged_in(st: &Store) -> ClflError {
	ClflError::new(Code::NeedsConsent, "not_logged_in", format!("not logged in to {}", st.server())).next("clfl login")
}

/// Read the scope words a person typed against the server's list. A near spelling is read by form
/// evidence and echoed; anything else is refused with the nearest names.
fn check_scopes(asked: &BTreeSet<Scope>, meta: &Meta, notes: &mut Vec<String>) -> Result<BTreeSet<Scope>, ClflError> {
	if meta.scopes_supported.is_empty() {
		return Ok(asked.clone());
	}
	let mut out = BTreeSet::new();
	for s in asked {
		if meta.scopes_supported.contains(s) {
			out.insert(s.clone());
			continue;
		}
		let best = meta.scopes_supported.iter().filter_map(|k| form_score(s, k).map(|sc| (sc, k))).max_by(|a, b| a.0.total_cmp(&b.0));
		match best {
			Some((sc, k)) => {
				notes.push(format!("\"{s}\" read as {k} (form {sc:.2})"));
				out.insert(k.clone());
			}
			None => {
				let mut near: Vec<(f64, &String)> = meta.scopes_supported.iter().map(|k| (strsim::jaro_winkler(s, k), k)).collect();
				near.sort_by(|a, b| b.0.total_cmp(&a.0));
				let near: Vec<&String> = near.iter().take(3).map(|x| x.1).collect();
				return Err(ClflError::new(Code::Usage, "unknown_scope", format!("the server offers no scope \"{s}\"; nearest: {}", near.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(", ")))
					.with("near", json!(near))
					.next("clfl login <scope ...>"));
			}
		}
	}
	Ok(out)
}

/// Start a consent: register a client for `redirect`, make the PKCE pair and the state, save the
/// pending login, and return it with the authorization URL. Asks for granted plus needed.
async fn begin(st: &Store, needed: &BTreeSet<Scope>, redirect: &str, plan: Option<String>, hold: &Holding, notes: &mut Vec<String>) -> Result<(Pending, String), ClflError> {
	let server = st.server();
	let meta = metadata(&server).await?;
	let mut want = check_scopes(needed, &meta, notes)?;
	// a login asks for what it holds plus what is new; a plan grant asks for exactly the plan's
	// scopes, and no refresh token: it lives for one plan
	if let Holding::Login { .. } = hold {
		if let Some(c) = current(st)? {
			want.extend(c.scopes());
		}
		if meta.scopes_supported.iter().any(|s| s == "offline_access") {
			want.insert("offline_access".into());
		}
	}
	let client_id = match plan_client(st, redirect, hold) {
		Some(c) => c,
		None => {
			let c = register(&meta, redirect).await?;
			if matches!(hold, Holding::Plan(_)) && PLAN_CLIENT == PlanClient::Reuse {
				store::write_json(&st.cache_file("plan-client"), &json!({"server": server, "redirect": redirect, "client_id": c}))?;
			}
			c
		}
	};
	let verifier = Secret::new(b64(&{
		let mut b = [0u8; 48];
		getrandom::fill(&mut b).expect("os randomness");
		b
	}));
	let state = Secret::new(store::random_hex(16));
	let p = Pending {
		id: format!("c{}", store::random_hex(2)),
		server: server.clone(),
		client_id,
		redirect: redirect.into(),
		verifier,
		state,
		scopes: want.iter().cloned().collect(),
		meta: meta.clone(),
		plan,
		bound: match hold {
			Holding::Plan(b) => Some(b.clone()),
			Holding::Login { .. } => None,
		},
		for_secs: match hold {
			Holding::Login { for_secs } => *for_secs,
			Holding::Plan(_) => None,
		},
		created: crate::auth::now(),
	};
	let mut u = url::Url::parse(&meta.authorization_endpoint).map_err(|e| ClflError::new(Code::Network, "metadata", format!("authorization_endpoint: {e}")))?;
	u.query_pairs_mut()
		.append_pair("response_type", "code")
		.append_pair("client_id", &p.client_id)
		.append_pair("redirect_uri", redirect)
		.append_pair("scope", &p.scopes.join(" "))
		.append_pair("state", p.state.expose())
		.append_pair("code_challenge", &pkce_challenge(p.verifier.expose()))
		.append_pair("code_challenge_method", "S256")
		.append_pair("resource", &server);
	store::write_json(&st.state.join("pending").join(format!("{}.json", p.id)), &p)?;
	Ok((p, u.to_string()))
}

async fn register(meta: &Meta, redirect: &str) -> Result<String, ClflError> {
	let reg = meta.registration_endpoint.clone().ok_or_else(|| ClflError::new(Code::Refused, "no_dcr", "the server offers no dynamic client registration"))?;
	let r = http()
		.post(&reg)
		.json(&json!({"client_name": "clfl", "redirect_uris": [redirect], "grant_types": ["authorization_code", "refresh_token"],
			"response_types": ["code"], "token_endpoint_auth_method": "none"}))
		.send()
		.await?;
	if !r.status().is_success() {
		return Err(ClflError::new(Code::Refused, "dcr_refused", format!("client registration answered HTTP {}", r.status().as_u16())));
	}
	let client: Value = r.json().await?;
	Ok(client.get("client_id").and_then(Value::as_str).ok_or_else(|| ClflError::new(Code::Refused, "dcr_refused", "client registration returned no client_id"))?.to_string())
}

/// The client a plan grant reuses, when `PLAN_CLIENT` says reuse and one was registered for this
/// server and redirect. A login always registers its own.
fn plan_client(st: &Store, redirect: &str, hold: &Holding) -> Option<String> {
	if !matches!(hold, Holding::Plan(_)) || PLAN_CLIENT != PlanClient::Reuse {
		return None;
	}
	let v: Value = store::read_json(&st.cache_file("plan-client"))?;
	if v["server"] == json!(st.server()) && v["redirect"] == json!(redirect) { v["client_id"].as_str().map(String::from) } else { None }
}

/// The port of the redirect a reused plan client was registered with, so the loopback listener
/// can bind it again.
fn plan_client_port(st: &Store) -> Option<u16> {
	if PLAN_CLIENT != PlanClient::Reuse {
		return None;
	}
	let v: Value = store::read_json(&st.cache_file("plan-client"))?;
	url::Url::parse(v["redirect"].as_str()?).ok()?.port()
}

fn load_pendings(st: &Store) -> Vec<Pending> {
	let mut v: Vec<Pending> = std::fs::read_dir(st.state.join("pending"))
		.map(|d| d.flatten().filter_map(|e| store::read_secret_json::<Pending>(&e.path()).ok().flatten()).collect())
		.unwrap_or_default();
	v.sort_by_key(|p| p.created);
	v
}

fn drop_pending(st: &Store, id: &str) {
	let _ = std::fs::remove_file(st.state.join("pending").join(format!("{id}.json")));
}

pub enum Finished {
	Login(Grant, Option<String>),
	Plan(PlanGrant),
}

/// Finish a consent from the address the browser landed on, or a bare code. `hold` is what the
/// caller expects: a login, or the plan grant for this plan with its digest now.
pub async fn finish(st: &Store, landed: &str, hold: &Holding) -> Result<Finished, ClflError> {
	let landed = landed.trim();
	let q: Vec<(String, String)> = if landed.contains('=') {
		let query = landed.split_once('?').map(|x| x.1).unwrap_or(landed);
		url::form_urlencoded::parse(query.as_bytes()).into_owned().collect()
	} else {
		vec![("code".into(), landed.into())]
	};
	let get = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone());
	let pendings = load_pendings(st);
	let p = match get("state") {
		Some(s) => pendings.into_iter().find(|p| ct_eq(p.state.expose(), &s)),
		None if !landed.contains('=') => pendings.into_iter().last(),
		None => None,
	}
	.ok_or_else(|| ClflError::new(Code::Usage, "state_mismatch", "this address does not belong to a login clfl started (state does not match)").next("clfl login"))?;
	if now() > p.created + PENDING_TTL {
		drop_pending(st, &p.id);
		return Err(ClflError::new(Code::NeedsConsent, "consent_expired", "that consent is older than 5 minutes; your old login is unchanged").next("clfl login"));
	}
	match get("iss") {
		Some(iss) if iss.trim_end_matches('/') != p.meta.issuer.trim_end_matches('/') => {
			return Err(ClflError::new(Code::Usage, "iss_mismatch", format!("the answer came from issuer {iss}, not {}", p.meta.issuer)).next("clfl login"));
		}
		None if p.meta.authorization_response_iss_parameter_supported && landed.contains('=') => {
			return Err(ClflError::new(Code::Usage, "iss_missing", "the server promises an iss parameter and this answer has none").next("clfl login"));
		}
		_ => {}
	}
	match (&p.bound, hold) {
		(Some(b), Holding::Login { .. }) => {
			return Err(ClflError::new(Code::Usage, "plan_consent", format!("this consent is for plan {}, and its tokens never go to the login", b.plan)).next(format!("clfl run {} finish=<the address>", b.plan)));
		}
		(None, Holding::Plan(want)) => {
			return Err(ClflError::new(Code::Usage, "login_consent", format!("this consent was begun for the login, not for plan {}", want.plan)).next("clfl login finish=<the address>"));
		}
		(Some(b), Holding::Plan(want)) if b.plan != want.plan => {
			return Err(ClflError::new(Code::Usage, "other_plan", format!("this consent is for plan {}, not {}", b.plan, want.plan)).next(format!("clfl run {} finish=<the address>", b.plan)));
		}
		(Some(b), Holding::Plan(want)) if b.digest != want.digest => {
			drop_pending(st, &p.id);
			return Err(ClflError::new(Code::Refused, "plan_changed", format!("plan {} changed after its consent began; the click was for the plan as it was. Nothing ran", b.plan)).next("say it again for a new plan"));
		}
		_ => {}
	}
	if let Some(e) = get("error") {
		drop_pending(st, &p.id);
		return Err(ClflError::new(Code::NeedsConsent, "consent_denied", format!("consent not given ({e}); your old login is unchanged")).next("clfl login"));
	}
	let code = get("code").ok_or_else(|| ClflError::usage("the address has no code"))?;
	let r = http()
		.post(&p.meta.token_endpoint)
		.form(&[
			("grant_type", "authorization_code"),
			("code", code.as_str()),
			("redirect_uri", p.redirect.as_str()),
			("client_id", p.client_id.as_str()),
			("code_verifier", p.verifier.expose()),
			("resource", p.server.as_str()),
		])
		.send()
		.await?;
	if !r.status().is_success() {
		return Err(ClflError::new(Code::NeedsConsent, "token_refused", format!("the token exchange was refused (HTTP {}); your old login is unchanged", r.status().as_u16())).next("clfl login"));
	}
	let t: Value = r.json().await?;
	drop_pending(st, &p.id);
	if p.bound.is_some() {
		return Ok(Finished::Plan(PlanGrant { creds: creds_from(&t, &p.client_id, &p.meta, &p.server, None, None)? }));
	}
	let old = current(st)?;
	let c = store_tokens(st, &t, &p.client_id, &p.meta, &p.server, None, p.for_secs.map(|s| now() + s))?;
	// the old grant is a separate grant at the server: revoke it now that the new one is stored
	if let Some(o) = old {
		revoke(&o, true).await;
	}
	Ok(Finished::Login(Grant { scopes: c.scopes(), expires_at: c.expires_at }, p.plan))
}

fn store_tokens(st: &Store, t: &Value, client_id: &str, meta: &Meta, server: &str, keep_refresh: Option<&Secret>, until: Option<u64>) -> Result<Creds, ClflError> {
	let c = creds_from(t, client_id, meta, server, keep_refresh, until)?;
	store::write_json(&st.creds_path(), &c)?;
	Ok(c)
}

fn creds_from(t: &Value, client_id: &str, meta: &Meta, server: &str, keep_refresh: Option<&Secret>, until: Option<u64>) -> Result<Creds, ClflError> {
	let access = t.get("access_token").and_then(Value::as_str).ok_or_else(|| ClflError::new(Code::Refused, "token_refused", "token reply without access_token"))?;
	let lifetime = t.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
	let c = Creds {
		server: server.into(),
		client_id: client_id.into(),
		access: Secret::new(access.into()),
		refresh: t.get("refresh_token").and_then(Value::as_str).map(|s| Secret::new(s.into())).or_else(|| keep_refresh.cloned()),
		scope: t.get("scope").and_then(Value::as_str).unwrap_or_default().split_whitespace().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" "),
		expires_at: now() + lifetime,
		lifetime,
		issuer: meta.issuer.clone(),
		token_endpoint: meta.token_endpoint.clone(),
		revocation_endpoint: meta.revocation_endpoint.clone(),
		until,
	};
	Ok(c)
}

/// Give a plan grant back: revoke its tokens at the server. True only when the server confirmed
/// every revoke.
pub async fn release(g: PlanGrant) -> bool {
	let want = 1 + g.creds.refresh.is_some() as usize;
	g.creds.revocation_endpoint.is_some() && revoke(&g.creds, true).await == want
}

/// On every start: a standing login past the end the person gave is revoked and removed.
/// (0012 says narrow it to the read scopes; narrowing needs a down-scoping refresh that is not
/// measured on Cloudflare, so the whole login ends and `clfl login` starts a new one.)
pub async fn expire(st: &Store) -> Result<Option<String>, ClflError> {
	let Some(c) = current(st)? else { return Ok(None) };
	match c.until {
		Some(u) if now() >= u => {
			let n = revoke_all(st).await?;
			Ok(Some(format!("the standing login ({}) ended; {n} tokens revoked at the server. clfl login to start again", c.scope)))
		}
		_ => Ok(None),
	}
}

/// RFC 7009. Best effort: a failed revoke is reported by the caller's next step, not fatal here.
async fn revoke_one(c: &Creds, tok: &Secret, hint: &str) -> bool {
	let Some(ep) = &c.revocation_endpoint else { return false };
	http()
		.post(ep)
		.form(&[("token", tok.expose()), ("token_type_hint", hint), ("client_id", c.client_id.as_str())])
		.send()
		.await
		.map(|r| r.status().is_success())
		.unwrap_or(false)
}

async fn revoke(c: &Creds, both: bool) -> usize {
	let mut n = 0;
	if let Some(r) = &c.refresh {
		n += revoke_one(c, r, "refresh_token").await as usize;
	}
	if both {
		n += revoke_one(c, &c.access, "access_token").await as usize;
	}
	n
}

/// A valid access token, refreshed under a lock when it is about to expire. Two processes that
/// both see an expiring token refresh once: the second re-reads after the lock and finds it fresh.
pub async fn fresh_access(st: &Store) -> Result<Secret, ClflError> {
	let c = current(st)?.ok_or_else(|| not_logged_in(st))?;
	if !c.expiring() {
		return Ok(c.access);
	}
	refresh(st, None).await
}

/// Refresh now. `rejected` is the access token the server just refused (a 401): if the stored one
/// already differs, another process refreshed and that one is returned.
pub async fn refresh(st: &Store, rejected: Option<&Secret>) -> Result<Secret, ClflError> {
	let _lock = store::lock(&st.state.join("credentials.lock"))?;
	let c = current(st)?.ok_or_else(|| not_logged_in(st))?;
	let someone_else = match rejected {
		Some(r) => &c.access != r,
		None => !c.expiring(),
	};
	if someone_else {
		return Ok(c.access);
	}
	let Some(rt) = c.refresh.clone() else {
		return Err(ClflError::new(Code::NeedsConsent, "expired", "the login expired and has no refresh token").next("clfl login"));
	};
	let r = http()
		.post(&c.token_endpoint)
		.form(&[("grant_type", "refresh_token"), ("refresh_token", rt.expose()), ("client_id", c.client_id.as_str()), ("resource", c.server.as_str())])
		.send()
		.await?;
	if !r.status().is_success() {
		return Err(ClflError::new(Code::NeedsConsent, "expired", format!("the login expired and the refresh was refused (HTTP {})", r.status().as_u16())).next("clfl login"));
	}
	let t: Value = r.json().await?;
	let meta = Meta { issuer: c.issuer.clone(), token_endpoint: c.token_endpoint.clone(), revocation_endpoint: c.revocation_endpoint.clone(), ..Meta::default() };
	let n = store_tokens(st, &t, &c.client_id, &meta, &c.server, Some(&rt), c.until)?;
	// the previous refresh token stays valid until the new one is used: revoke it now
	if n.refresh.as_ref() != Some(&rt) {
		revoke_one(&c, &rt, "refresh_token").await;
	}
	Ok(n.access)
}

/// Logout: revoke both tokens at the server, then delete the local credentials.
pub async fn revoke_all(st: &Store) -> Result<usize, ClflError> {
	let Some(c) = current(st)? else { return Ok(0) };
	let n = revoke(&c, true).await;
	std::fs::remove_file(st.creds_path()).map_err(|e| ClflError::io(e, "remove credentials"))?;
	Ok(n)
}

pub fn grant(st: &Store) -> Result<Option<Grant>, ClflError> {
	Ok(current(st)?.map(|c| Grant { scopes: c.scopes(), expires_at: c.expires_at }))
}

pub enum Consent {
	/// Open a browser, listen on 127.0.0.1, race a pasted address. `show` is a plan page the
	/// browser opens first, when no terminal showed the plan; it is display and approves nothing.
	Browser { show: Option<String> },
	/// Agent step one: reply with the URL and a pending id. `plan` is a hint for the next step.
	Pending { plan: Option<String> },
	/// Agent step two.
	Finish { redirect: String },
}

pub enum Ensured {
	Login(Grant, Option<String>),
	Plan(PlanGrant),
	Pending { url: String, pending: String, asking: Vec<Scope> },
}

impl From<Finished> for Ensured {
	fn from(f: Finished) -> Ensured {
		match f {
			Finished::Login(g, p) => Ensured::Login(g, p),
			Finished::Plan(g) => Ensured::Plan(g),
		}
	}
}

/// The redirect a headless consent registers. Nobody listens there: the user copies the address
/// bar after approving (open question 2 decides whether Cloudflare matches the port).
const HEADLESS_REDIRECT: &str = "http://127.0.0.1:8976/callback";

pub async fn ensure(needed: &BTreeSet<Scope>, how: Consent, hold: Holding, st: &Store, say: &dyn Fn(&str), notes: &mut Vec<String>) -> Result<Ensured, ClflError> {
	match how {
		Consent::Finish { redirect } => finish(st, &redirect, &hold).await.map(Ensured::from),
		Consent::Pending { plan } => {
			let (p, url) = begin(st, needed, HEADLESS_REDIRECT, plan, &hold, notes).await?;
			Ok(Ensured::Pending { url, pending: p.id, asking: p.scopes })
		}
		Consent::Browser { show } => browser(st, needed, &hold, show, say, notes).await.map(Ensured::from),
	}
}

/// The command that opens a URL for the user: $BROWSER (first entry, `%s` replaced), else
/// `open` on macOS, xdg-open only when a display exists. Never a guess beyond that.
fn opener(url: &str) -> Option<std::process::Command> {
	if let Some(b) = std::env::var("BROWSER").ok().filter(|b| !b.trim().is_empty()) {
		let first = b.split(':').next().unwrap_or_default().to_string();
		let mut parts: Vec<String> = first.split_whitespace().map(String::from).collect();
		if parts.is_empty() {
			return None;
		}
		if parts.iter().any(|p| p.contains("%s")) {
			parts = parts.into_iter().map(|p| p.replace("%s", url)).collect();
		} else {
			parts.push(url.into());
		}
		let mut c = std::process::Command::new(&parts[0]);
		c.args(&parts[1..]);
		return Some(c);
	}
	if cfg!(target_os = "macos") {
		let mut c = std::process::Command::new("open");
		c.arg(url);
		return Some(c);
	}
	if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
		let mut c = std::process::Command::new("xdg-open");
		c.arg(url);
		return Some(c);
	}
	None
}

pub fn can_open_browser() -> bool {
	opener("x").is_some()
}

async fn browser(st: &Store, needed: &BTreeSet<Scope>, hold: &Holding, show: Option<String>, say: &dyn Fn(&str), notes: &mut Vec<String>) -> Result<Finished, ClflError> {
	let mut listener = None;
	if let (Holding::Plan(_), Some(port)) = (hold, plan_client_port(st)) {
		listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.ok();
	}
	let listener = match listener {
		Some(l) => l,
		None => tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| ClflError::io(e, "loopback listener"))?,
	};
	let port = listener.local_addr().map_err(|e| ClflError::io(e, "loopback listener"))?.port();
	let (p, url) = begin(st, needed, &format!("http://127.0.0.1:{port}/callback"), None, hold, notes).await?;
	let page = show.map(|s| plan_page(&s, &url));
	let open = if page.is_some() { format!("http://127.0.0.1:{port}/plan") } else { url.clone() };
	say(&format!("opening browser ({}{})", p.scopes.join(" "), if matches!(hold, Holding::Plan(_)) { ", this plan only" } else { "" }));
	// Cloudflare's page preselects a request of reads only; one holding a write opens with nothing
	// chosen (its PRESELECT is false, 2026-12-16), so say the one choice that grants exactly it
	if p.scopes.iter().any(|s| s.ends_with(".write")) {
		say("on the page choose \"Requested scopes\", then Continue");
	}
	let mut child = match opener(&open) {
		Some(mut c) => c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().ok(),
		None => None,
	};
	if child.is_none() {
		say(&format!("open this address and click Authorize:\n  {url}"));
	}
	say("waiting\u{2026} or paste the address you land on + Enter");
	// a pasted address races the listener; only on a terminal, so a pipe never blocks on stdin
	let term = std::io::IsTerminal::is_terminal(&std::io::stdin());
	let mut tick = tokio::time::interval(Duration::from_millis(150));
	let landed = tokio::time::timeout(Duration::from_secs(300), async {
		loop {
			tokio::select! {
				a = listener.accept() => {
					let Ok((sock, _)) = a else { continue };
					if let Some(q) = callback(sock, page.as_deref()).await { return Some(format!("http://127.0.0.1:{port}/callback?{q}")); }
				}
				// a pasted line is taken only while waiting; no terminal, and the listener alone decides
				_ = tick.tick(), if term => if let Some(l) = crate::render::try_line().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()) { return Some(l) },
			}
		}
	})
	.await
	.ok()
	.flatten();
	if let Some(c) = child.as_mut() {
		let _ = c.wait();
	}
	let Some(landed) = landed else {
		drop_pending(st, &p.id);
		return Err(ClflError::new(Code::NeedsConsent, "no_callback", "no answer from the browser within 5 minutes; your old login is unchanged").next("clfl login headless"));
	};
	finish(st, &landed, hold).await
}

fn html_escape(s: &str) -> String {
	s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The plan page: clfl's own rendering of the plan, then one link on to the server's consent.
/// Display only: it records nothing and approves nothing; the server's page does that.
fn plan_page(plan_text: &str, consent_url: &str) -> String {
	format!(
		"<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><title>clfl plan</title>\
<style>body{{font:15px/1.5 ui-monospace,monospace;max-width:44em;margin:3em auto;padding:0 1em}}pre{{white-space:pre-wrap}}a{{font-weight:700}}</style></head>\
<body><p>An agent or a script asked clfl to run this plan. It runs only if you click Authorize on the server's own page next.</p><pre>{}</pre>\
<p><a id=\"go\" href=\"{}\">Review it on the server's consent page</a></p><p>If you did not expect this, close the tab. Nothing runs.</p></body></html>",
		html_escape(plan_text),
		html_escape(consent_url)
	)
}

/// The page the browser lands on: a cloud hands a key to a terminal, or keeps it when consent was denied.
/// Static apart from the variant; nothing from the request is echoed into it.
fn landing(denied: bool) -> String {
	include_str!("landing.html").replace("{{state}}", if denied { "no" } else { "ok" })
}

/// Read one HTTP request on the loopback listener. Returns its query when it is the callback.
async fn callback(sock: tokio::net::TcpStream, plan: Option<&str>) -> Option<String> {
	let mut r = BufReader::new(sock);
	let mut line = String::new();
	r.read_line(&mut line).await.ok()?;
	loop {
		let mut h = String::new();
		if r.read_line(&mut h).await.ok()? == 0 || h == "\r\n" || h == "\n" {
			break;
		}
	}
	let path = line.split_whitespace().nth(1)?.to_string();
	let ok = path.starts_with("/callback?") && (path.contains("code=") || path.contains("error="));
	let (status, ctype, body) = match plan {
		_ if ok => ("200 OK", "text/html; charset=utf-8", landing(path.contains("error="))),
		Some(p) if path == "/plan" => ("200 OK", "text/html; charset=utf-8", p.to_string()),
		_ => ("404 Not Found", "text/plain", "not found".to_string()),
	};
	let resp = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len());
	let mut s = r.into_inner();
	let _ = s.write_all(resp.as_bytes()).await;
	let _ = s.shutdown().await;
	ok.then(|| path.split_once('?').map(|x| x.1.to_string()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn pkce_s256_matches_python_hashlib() {
		assert_eq!(pkce_challenge("dBjftJeZ4CVP-mJ92K9q2CYs0O0Krbp6AMeKmPwBWmQ"), "IZAaIDOcfXnPoqn3vuMES1uxd_0ADFC3xq4cH5JeE68");
	}
	#[test]
	fn landing_has_two_variants_and_no_placeholder() {
		let (ok, no) = (landing(false), landing(true));
		assert!(ok.contains(r#"<body class="ok">"#) && no.contains(r#"<body class="no">"#));
		assert!(!ok.contains("{{") && ok.len() < 8192);
	}
	#[test]
	fn secret_debug_is_redacted() {
		let c = Secret::new("tok-123".into());
		assert_eq!(format!("{c:?}"), "[redacted]");
	}
	#[test]
	fn constant_time_eq() {
		assert!(ct_eq("abc", "abc"));
		assert!(!ct_eq("abc", "abd"));
		assert!(!ct_eq("abc", "ab"));
	}
}
