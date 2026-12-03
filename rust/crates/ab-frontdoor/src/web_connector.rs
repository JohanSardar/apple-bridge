use ab_trust::{
    Authority, Error, Grant,
    oauth::{self, Client, Code},
};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub id: String,
    pub code: String,
    pub show_code: bool,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    pub client_name: String,
    pub redirect_host: String,
    pub scopes: Vec<Grant>,
    pub access: String,
    pub expires_at: String,
}
#[derive(Debug)]
pub(crate) struct Pending {
    pub summary: Summary,
    pub client: Client,
    pub oauth: Code,
    pub state: String,
    pub origin: String,
    pub route: String,
    pub expires: Instant,
    pub redirect: Option<String>,
    pub attempts: u8,
}
#[derive(Debug, Serialize)]
pub(crate) struct Poll {
    pub redirect: String,
    pub show_code: bool,
}
pub(crate) fn source_of(origin: &str) -> &'static str {
    if origin.starts_with("http://") {
        "this_mac"
    } else {
        "tailnet"
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn decision(
    authority: &Authority,
    client: &Client,
    mut code: Code,
    state: &str,
    origin: &str,
    route: &str,
    approve: bool,
    level: &str,
    grants: &[Grant],
) -> Result<String, Error> {
    let mut dest = url::Url::parse(&code.redirect_uri).map_err(|_| Error::Invalid)?;
    let mut query: std::collections::BTreeMap<String, String> = dest
        .query_pairs()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    query.insert("state".into(), state.into());
    query.insert("iss".into(), origin.into());
    if approve {
        let over_public_host = origin.starts_with("https://");
        let (agent, _) =
            authority.create_oauth_agent(&client.client_name, level, grants, over_public_host)?;
        if over_public_host {
            authority.record_connection(&agent.id, origin, route)?;
        }
        code.principal.clone_from(&agent.id);
        match authority.issue_oauth_code(code) {
            Ok(raw) => {
                query.insert("code".into(), raw);
            }
            Err(error) => {
                authority.update(|d| {
                    if let Some(p) = d.principals.iter_mut().find(|p| p.id == agent.id) {
                        p.token_hash.clear();
                        p.revision += 1;
                        p.extra.insert(
                            "revoked_at".into(),
                            jiff::Timestamp::now().to_string().into(),
                        );
                    }
                    Ok(())
                })?;
                return Err(error);
            }
        }
    } else {
        query.insert("error".into(), "access_denied".into());
    }
    dest.set_query(Some(
        &url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(&query)
            .finish(),
    ));
    Ok(dest.into())
}
pub const AGENT_SERVICES: [&str; 11] = [
    "calendar",
    "reminders",
    "notes",
    "contacts",
    "messages",
    "mail",
    "photos",
    "files",
    "usage",
    "location",
    "maps",
];
const ASK_LIFETIME: Duration = Duration::from_mins(5);
const ASK_ABANDONED: Duration = Duration::from_secs(20);
const ASK_COLLECTION: Duration = Duration::from_secs(30);
const ASKS_WAITING: usize = 8;
const LOCAL_PANEL_RETRY: Duration = Duration::from_secs(3);

fn ask_expiry() -> Result<String, Error> {
    jiff::Timestamp::now()
        .checked_add(ASK_LIFETIME)
        .map(|expires| expires.to_string())
        .map_err(|_| Error::Unavailable)
}
#[derive(Debug)]
struct AgentAsk {
    summary: Summary,
    secret: String,
    expires: Instant,
    seen: Instant,
    last_announced: Instant,
    identity: Option<String>,
    outcome: Option<bool>,
    token: Option<String>,
    collected: bool,
}
impl AgentAsk {
    fn refresh(&mut self, now: Instant) -> Result<(), Error> {
        self.summary.expires_at = ask_expiry()?;
        self.seen = now;
        self.expires = now + ASK_LIFETIME;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct AgentTicket {
    pub id: String,
    pub secret: String,
    pub expires_at: String,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct AgentAnswer {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
}
pub struct Connectors {
    authority: Arc<Authority>,
    pending: Mutex<HashMap<String, Pending>>,
    asks: Mutex<HashMap<String, AgentAsk>>,
    waiting: OnceLock<Arc<dyn Fn() + Send + Sync>>,
}
impl std::fmt::Debug for Connectors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connectors").finish_non_exhaustive()
    }
}
impl Connectors {
    pub fn new(authority: Arc<Authority>) -> Arc<Self> {
        Arc::new(Self {
            authority,
            pending: Mutex::default(),
            asks: Mutex::default(),
            waiting: OnceLock::new(),
        })
    }
    pub fn on_waiting(&self, notify: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.waiting.set(notify);
    }
    pub(crate) fn begin(
        &self,
        client: Client,
        code: Code,
        state: &str,
        origin: &str,
        route: &str,
        scopes: Vec<Grant>,
    ) -> Result<Summary, Error> {
        let mut memory = self.pending.lock().map_err(|_| Error::Unavailable)?;
        memory.retain(|_, p| p.expires > Instant::now());
        if memory.len() >= 128 {
            return Err(Error::Unavailable);
        }
        let matching = loop {
            let raw = oauth::token(3);
            let number = raw
                .bytes()
                .fold(0u32, |n, b| (n * 256 + u32::from(b)) % 10000);
            let candidate = format!("{number:04}");
            if !memory.values().any(|p| p.summary.code == candidate) {
                break candidate;
            }
        };
        let dest = url::Url::parse(&code.redirect_uri).map_err(|_| Error::Invalid)?;
        let source = source_of(origin);
        let summary = Summary {
            id: format!("connector:{}", oauth::token(32)),
            code: matching,
            show_code: false,
            source: source.into(),
            resource: None,
            client_name: client.client_name.clone(),
            redirect_host: dest.authority().into(),
            access: crate::web_pages::access_sentence(&scopes),
            scopes,
            expires_at: {
                let now = jiff::Timestamp::now();
                jiff::Timestamp::new(now.as_second() + 300, now.subsec_nanosecond())
                    .map_err(|_| Error::Unavailable)?
                    .to_string()
            },
        };
        memory.insert(
            summary.id.clone(),
            Pending {
                summary: summary.clone(),
                client,
                oauth: code,
                state: state.into(),
                origin: origin.into(),
                route: route.into(),
                expires: Instant::now() + Duration::from_mins(5),
                redirect: None,
                attempts: 0,
            },
        );
        self.reveal(&mut memory);
        let summary = memory
            .get(&summary.id)
            .map_or(summary, |p| p.summary.clone());
        drop(memory);
        if let Some(waiting) = self.waiting.get() {
            waiting();
        }
        Ok(summary)
    }
    fn reveal(&self, memory: &mut HashMap<String, Pending>) {
        let asking = self.asks.lock().map_or(0, |asks| {
            asks.values()
                .filter(|a| a.outcome.is_none() && a.expires > Instant::now())
                .count()
        });
        let waiting = memory.values().filter(|p| p.redirect.is_none()).count() + asking;
        for p in memory.values_mut().filter(|p| p.redirect.is_none()) {
            if waiting > 1 {
                p.summary.show_code = true;
            }
        }
    }
    pub fn pending(&self) -> Result<Vec<Summary>, Error> {
        let mut memory = self.pending.lock().map_err(|_| Error::Unavailable)?;
        memory.retain(|_, p| p.expires > Instant::now());
        self.reveal(&mut memory);
        let mut waiting: Vec<Summary> = memory
            .values()
            .filter(|p| p.redirect.is_none())
            .map(|p| p.summary.clone())
            .collect();
        drop(memory);
        let mut asks = self.asks.lock().map_err(|_| Error::Unavailable)?;
        asks.retain(|_, a| a.expires > Instant::now());
        waiting.extend(
            asks.values()
                .filter(|a| a.outcome.is_none())
                .map(|a| a.summary.clone()),
        );
        Ok(waiting)
    }
    pub fn ask_for_agent(
        &self,
        name: &str,
        source: &str,
        resource: Option<String>,
        identity: Option<&str>,
    ) -> Result<AgentTicket, Error> {
        let name = name.trim();
        if name.is_empty()
            || name.len() > 60
            || name.chars().any(char::is_control)
            || !["this_mac", "tailnet"].contains(&source)
            || (source == "tailnet" && resource.is_none())
        {
            return Err(Error::Invalid);
        }
        if self.waiting.get().is_none() {
            return Err(Error::Unavailable);
        }
        let mut asks = self.asks.lock().map_err(|_| Error::Unavailable)?;
        let now = Instant::now();
        asks.retain(|_, a| a.expires > now);
        let repeated = asks.values_mut().find(|a| {
            identity.is_some()
                && a.identity.as_deref() == identity
                && a.outcome.is_none()
                && a.summary.source == source
                && a.summary.client_name == name
                && a.summary.resource == resource
        });
        if let Some(ask) = repeated {
            ask.refresh(now)?;
            let ticket = AgentTicket {
                id: ask.summary.id.clone(),
                secret: ask.secret.clone(),
                expires_at: ask.summary.expires_at.clone(),
            };
            return Ok(ticket);
        }
        if asks.values().filter(|a| a.outcome.is_none()).count() >= ASKS_WAITING {
            let abandoned = asks
                .iter()
                .filter(|(_, a)| a.outcome.is_none() && now.duration_since(a.seen) >= ASK_ABANDONED)
                .min_by_key(|(_, a)| a.seen)
                .map(|(id, _)| id.clone())
                .ok_or(Error::Unavailable)?;
            asks.remove(&abandoned);
        }
        let scopes = agent_scopes();
        let expires_at = ask_expiry()?;
        let id = format!("agent:{}", oauth::token(32));
        let secret = oauth::token(32);
        asks.insert(
            id.clone(),
            AgentAsk {
                summary: Summary {
                    id: id.clone(),
                    code: oauth::token(12)
                        .chars()
                        .filter(char::is_ascii_alphanumeric)
                        .take(12)
                        .collect(),
                    show_code: false,
                    source: source.into(),
                    resource,
                    client_name: name.into(),
                    redirect_host: String::new(),
                    access: crate::web_pages::access_sentence(&scopes),
                    scopes,
                    expires_at: expires_at.clone(),
                },
                secret: secret.clone(),
                expires: now + ASK_LIFETIME,
                seen: now,
                last_announced: now,
                identity: identity.map(str::to_owned),
                outcome: None,
                token: None,
                collected: false,
            },
        );
        drop(asks);
        self.announce();
        Ok(AgentTicket {
            id,
            secret,
            expires_at,
        })
    }
    fn announce(&self) {
        if let Some(waiting) = self.waiting.get() {
            waiting();
        }
    }
    pub fn agent_answer(&self, id: &str, secret: &str) -> Result<AgentAnswer, Error> {
        self.agent_answer_at(id, secret, None)
    }
    pub fn agent_answer_at(
        &self,
        id: &str,
        secret: &str,
        expected_resource: Option<&str>,
    ) -> Result<AgentAnswer, Error> {
        let mut asks = self.asks.lock().map_err(|_| Error::Unavailable)?;
        let now = Instant::now();
        asks.retain(|_, a| a.expires > now);
        let ask = asks
            .get_mut(id)
            .filter(|a| {
                !secret.is_empty()
                    && a.secret.len() == secret.len()
                    && a.secret
                        .bytes()
                        .zip(secret.bytes())
                        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
                        == 0
            })
            .ok_or(Error::Unauthorized)?;
        if expected_resource
            .is_some_and(|expected| ask.summary.resource.as_deref() != Some(expected))
        {
            asks.remove(id);
            return Err(Error::Invalid);
        }
        let answer = match ask.outcome {
            None => {
                ask.refresh(now)?;
                let reopen = ask.summary.source == "this_mac"
                    && ask.summary.resource.is_none()
                    && now.duration_since(ask.last_announced) >= LOCAL_PANEL_RETRY;
                if reopen {
                    ask.last_announced = now;
                    drop(asks);
                    self.announce();
                }
                return Ok(AgentAnswer {
                    state: "waiting",
                    token: None,
                    mcp: None,
                    header: None,
                });
            }
            Some(true) => {
                let token = if let Some(token) = &ask.token {
                    token.clone()
                } else {
                    let expires = jiff::Timestamp::now()
                        .checked_add(jiff::SignedDuration::from_hours(24 * 365))
                        .ok();
                    let (_, token) = self.authority.create_agent_for_resource(
                        &ask.summary.client_name,
                        ab_trust::AgentLevel::DEFAULT,
                        ask.summary.scopes.clone(),
                        expires,
                        ask.summary.resource.as_deref(),
                    )?;
                    ask.token = Some(token.clone());
                    token
                };
                AgentAnswer {
                    state: "allowed",
                    mcp: ask.summary.resource.clone(),
                    header: ask
                        .summary
                        .resource
                        .as_ref()
                        .map(|_| format!("Authorization: Bearer {token}")),
                    token: Some(token),
                }
            }
            Some(false) => AgentAnswer {
                state: "denied",
                token: None,
                mcp: None,
                header: None,
            },
        };
        if !ask.collected {
            ask.collected = true;
            ask.expires = now + ASK_COLLECTION;
        }
        Ok(answer)
    }
    fn decide_ask(&self, id: &str, approve: bool) -> Result<(), Error> {
        let mut asks = self.asks.lock().map_err(|_| Error::Unavailable)?;
        let ask = asks
            .get_mut(id)
            .filter(|a| a.expires > Instant::now() && a.outcome.is_none())
            .ok_or(Error::Unauthorized)?;
        ask.outcome = Some(approve);
        Ok(())
    }
    pub fn decide(&self, id: &str, matching: &str, approve: bool) -> Result<(), Error> {
        if id.starts_with("agent:") {
            return self.decide_ask(id, approve);
        }
        let mut memory = self.pending.lock().map_err(|_| Error::Unavailable)?;
        let p = memory
            .get_mut(id)
            .filter(|p| p.expires > Instant::now() && p.redirect.is_none() && p.attempts < 5)
            .ok_or(Error::Unauthorized)?;
        p.attempts += 1;
        if p.summary.code != matching {
            return Err(Error::Unauthorized);
        }
        p.redirect = Some(decision(
            &self.authority,
            &p.client,
            p.oauth.clone(),
            &p.state,
            &p.origin,
            &p.route,
            approve,
            ab_trust::AgentLevel::DEFAULT_NAME,
            &p.summary.scopes,
        )?);
        Ok(())
    }
    pub(crate) fn poll(&self, id: &str, origin: &str) -> Result<Poll, Error> {
        let mut memory = self.pending.lock().map_err(|_| Error::Unavailable)?;
        memory.retain(|_, p| p.expires > Instant::now());
        self.reveal(&mut memory);
        let p = memory
            .get(id)
            .filter(|p| p.origin == origin)
            .ok_or(Error::Unauthorized)?;
        let show_code = p.summary.show_code;
        if let Some(redirect) = p.redirect.clone() {
            memory.remove(id);
            Ok(Poll {
                redirect,
                show_code,
            })
        } else {
            Ok(Poll {
                redirect: String::new(),
                show_code,
            })
        }
    }
}

fn agent_scopes() -> Vec<Grant> {
    AGENT_SERVICES
        .iter()
        .filter(|service| ab_trust::agent_source(service))
        .flat_map(|service| [format!("{service}:read"), format!("{service}:write")])
        .filter_map(|scope| Grant::parse(&scope).ok())
        .collect()
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn queue() -> (tempfile::TempDir, Arc<Connectors>) {
        let dir = tempfile::tempdir().expect("temp home");
        let authority = Arc::new(Authority::open(dir.path()).expect("authority"));
        (dir, Connectors::new(authority))
    }

    fn client() -> Client {
        Client {
            client_id: "https://app.example/oauth/client-metadata".into(),
            client_name: "Example App".into(),
            redirect_uris: vec!["https://app.example/callback".into()],
            ..Client::default()
        }
    }

    fn request(queue: &Connectors, origin: &str) -> Summary {
        queue
            .begin(
                client(),
                Code {
                    client_id: client().client_id,
                    redirect_uri: "https://app.example/callback".into(),
                    challenge: "x".into(),
                    resource: format!("{origin}/mcp"),
                    ..Code::default()
                },
                "state",
                origin,
                "tailnet",
                vec![Grant::parse("calendar:read").expect("grant")],
            )
            .expect("begin")
    }

    #[test]
    fn a_request_on_any_host_reaches_the_owner_and_only_its_origin_gets_the_result() {
        let (_home, queue) = queue();
        let summary = request(&queue, "https://mac.example.ts.net:8443");
        assert_eq!(queue.pending().expect("pending").len(), 1);
        assert_eq!(
            queue
                .poll(&summary.id, "https://mac.example.ts.net:8443")
                .expect("poll")
                .redirect,
            ""
        );
        queue
            .decide(&summary.id, &summary.code, true)
            .expect("decide");
        assert!(
            queue
                .poll(&summary.id, "https://other.example.com")
                .is_err()
        );
        let redirect = queue
            .poll(&summary.id, "https://mac.example.ts.net:8443")
            .expect("poll")
            .redirect;
        assert!(redirect.starts_with("https://app.example/callback?"));
        assert!(redirect.contains("iss=https%3A%2F%2Fmac.example.ts.net%3A8443"));
        assert!(redirect.contains("code="));
        assert!(
            queue
                .poll(&summary.id, "https://mac.example.ts.net:8443")
                .is_err(),
            "single use"
        );
    }

    #[test]
    fn an_app_allowed_on_the_mac_acts_without_asking_first() {
        let (_home, queue) = queue();
        let summary = request(&queue, "https://mac.example.ts.net:8443");
        queue
            .decide(&summary.id, &summary.code, true)
            .expect("decide");
        let agents = queue.authority.agents().expect("agents");
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].level, "full");
        assert!(agents[0].remote);
    }

    #[test]
    fn a_wrong_code_is_refused_and_attempts_are_limited() {
        let (_home, queue) = queue();
        let summary = request(&queue, "https://mac.example.ts.net:8443");
        let wrong = if summary.code == "0000" {
            "0001"
        } else {
            "0000"
        };
        for _ in 0..5 {
            assert!(queue.decide(&summary.id, wrong, true).is_err());
        }
        assert!(
            queue.decide(&summary.id, &summary.code, true).is_err(),
            "locked out"
        );
    }

    #[test]
    fn the_code_shows_only_when_a_request_could_be_confused() {
        let (home, queue) = queue();
        let local = request(&queue, "http://127.0.0.1:7780");
        assert!(!local.show_code, "one request from this Mac needs no code");
        let second = request(&queue, "http://127.0.0.1:7780");
        assert!(second.show_code, "two at once must be told apart");
        assert!(
            queue
                .pending()
                .expect("pending")
                .iter()
                .all(|p| p.show_code)
        );
        assert!(
            queue
                .poll(&local.id, "http://127.0.0.1:7780")
                .expect("poll")
                .show_code
        );

        drop(home);
    }

    #[test]
    fn agent_codes_are_ones_the_owner_can_pass_to_bridge_connectors() {
        let (_home, queue) = queue();
        queue.on_waiting(Arc::new(|| {}));
        for _ in 0..64 {
            let ticket = queue
                .ask_for_agent("Claude Code in T3 Code", "this_mac", None, None)
                .expect("ask");
            let pending = queue.pending().expect("pending");
            let code = &pending
                .iter()
                .find(|s| s.id == ticket.id)
                .expect("waiting")
                .code;
            assert!(
                !code.is_empty()
                    && code.len() <= 16
                    && code.chars().all(|c| c.is_ascii_alphanumeric()),
                "{code}"
            );
            queue.decide(&ticket.id, code, false).expect("deny");
        }
    }

    #[test]
    fn an_agent_allowed_on_the_mac_can_read_as_well_as_change() {
        let (_home, queue) = queue();
        queue.on_waiting(Arc::new(|| {}));
        let ticket = queue
            .ask_for_agent(
                "Grok Bot",
                "tailnet",
                Some("https://mac.example.ts.net:8443/mcp".into()),
                None,
            )
            .expect("ask");
        queue.decide(&ticket.id, "", true).expect("allow");
        queue
            .agent_answer(&ticket.id, &ticket.secret)
            .expect("collect");
        let agents = queue.authority.agents().expect("agents");
        let grants: Vec<&str> = agents[0].grants.iter().map(Grant::as_str).collect();
        for scope in [
            "messages:read",
            "messages:write",
            "reminders:read",
            "calendar:read",
        ] {
            assert!(grants.contains(&scope), "{scope} missing from {grants:?}");
        }
    }

    #[test]
    fn consent_without_collection_leaves_no_active_key() {
        let (_home, queue) = queue();
        queue.on_waiting(Arc::new(|| {}));
        let ticket = queue
            .ask_for_agent(
                "Grok Bot",
                "this_mac",
                Some("https://mac.example.ts.net:8443/mcp".into()),
                None,
            )
            .expect("ask");
        queue.decide(&ticket.id, "", true).expect("late Allow");
        assert!(queue.authority.agents().expect("agents").is_empty());
        queue
            .asks
            .lock()
            .expect("asks")
            .get_mut(&ticket.id)
            .expect("request")
            .expires = Instant::now();
        assert!(queue.agent_answer(&ticket.id, &ticket.secret).is_err());
        assert!(queue.authority.agents().expect("agents").is_empty());
    }

    #[test]
    fn an_address_mismatch_after_allow_discards_consent_without_a_key() {
        let (_home, queue) = queue();
        queue.on_waiting(Arc::new(|| {}));
        let resource = "https://mac.example.ts.net:8443/mcp";
        let ticket = queue
            .ask_for_agent("Grok Bot", "this_mac", Some(resource.into()), None)
            .expect("ask");
        let pending = queue.pending().expect("pending");
        let shown = serde_json::to_value(&pending[0]).expect("Helper request");
        assert_eq!(shown["resource"], resource);
        queue.decide(&ticket.id, "", true).expect("Allow");
        assert!(
            queue
                .agent_answer_at(
                    &ticket.id,
                    &ticket.secret,
                    Some("https://other.example.ts.net:8443/mcp")
                )
                .is_err()
        );
        assert!(queue.authority.agents().expect("agents").is_empty());
        assert!(
            queue
                .agent_answer_at(&ticket.id, &ticket.secret, Some(resource))
                .is_err()
        );
    }

    #[test]
    fn polling_refreshes_expiry_and_only_retries_local_panels() {
        use std::sync::atomic::{AtomicU32, Ordering};

        let (_home, queue) = queue();
        let announced = Arc::new(AtomicU32::new(0));
        let count = announced.clone();
        queue.on_waiting(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));

        for resource in [None, Some("https://mac.example.ts.net:8443/mcp")] {
            let ticket = queue
                .ask_for_agent(
                    "Fixture",
                    "this_mac",
                    resource.map(str::to_owned),
                    Some("fixture"),
                )
                .expect("ask");
            let initial_count = announced.load(Ordering::SeqCst);
            queue
                .asks
                .lock()
                .expect("asks")
                .get_mut(&ticket.id)
                .expect("ticket")
                .summary
                .expires_at = "2000-01-01T00:00:00Z".into();
            let repeated = queue
                .ask_for_agent(
                    "Fixture",
                    "this_mac",
                    resource.map(str::to_owned),
                    Some("fixture"),
                )
                .expect("repeat");
            assert_eq!(ticket.id, repeated.id);
            assert!(repeated.expires_at.as_str() > "2000-01-01T00:00:00Z");
            queue
                .agent_answer(&ticket.id, &ticket.secret)
                .expect("poll");
            assert_eq!(announced.load(Ordering::SeqCst), initial_count);

            {
                let mut asks = queue.asks.lock().expect("asks");
                let ask = asks.get_mut(&ticket.id).expect("ticket");
                ask.last_announced = Instant::now()
                    .checked_sub(LOCAL_PANEL_RETRY)
                    .expect("retry deadline");
                ask.summary.expires_at = "2000-01-01T00:00:00Z".into();
            }
            queue
                .agent_answer(&ticket.id, &ticket.secret)
                .expect("poll after Helper exits");
            assert_eq!(
                announced.load(Ordering::SeqCst),
                initial_count + u32::from(resource.is_none())
            );
            let pending = queue.pending().expect("pending");
            let summary = pending
                .iter()
                .find(|summary| summary.id == ticket.id)
                .expect("ticket");
            assert!(summary.expires_at.as_str() > "2000-01-01T00:00:00Z");
            queue.decide(&ticket.id, "", false).expect("deny");
        }
    }

    #[test]
    fn waiting_is_announced() {
        let (_home, queue) = queue();
        let told = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count = told.clone();
        queue.on_waiting(Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        request(&queue, "https://mac.example.ts.net:8443");
        assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
