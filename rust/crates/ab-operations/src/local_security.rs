#![allow(clippy::expect_used, clippy::panic, clippy::default_trait_access)]
use super::*;
use crate::approval_review::{OwnerReview, Preview, phone_decision_hash};
use crate::{GatewayStore, LocalQueryStore};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::Mutex as StdMutex;
#[path = "local_security/admission_tests.rs"]
mod admission_tests;
#[path = "local_security/photos_tests.rs"]
mod photos_tests;

#[derive(Debug)]
struct TestIdentity(Principal);
impl Identity for TestIdentity {
    fn authenticate(&self, _: &str) -> Result<Principal, Error> {
        Err(Code::Unsupported.into())
    }
    fn current(&self, p: &Principal) -> Result<Principal, Error> {
        Ok(p.clone())
    }
    fn sign(&self, _: &Principal, _: &str, _: &str) -> Result<String, Error> {
        Ok("synthetic-delegation".into())
    }
    fn approval_principal(&self, _: &str, _: &str, _: &str) -> Result<Principal, Error> {
        Ok(self.0.clone())
    }
}
#[derive(Debug)]
struct TestCodec;
impl Codec for TestCodec {
    fn json(&self, bytes: &[u8]) -> Result<Vec<u8>, Error> {
        Ok(bytes.to_vec())
    }
    fn command_hash(&self, c: &Command) -> Result<String, Error> {
        ab_trust::wire::gojson::CommandHash {
            op: &c.op,
            args: c.args.get().as_bytes(),
            version: c.expected_version,
            expires: GoTime::parse(&c.expires_at).map_err(|_| Code::Invalid)?,
            era: &c.admission_era,
        }
        .digest()
        .map_err(|_| Code::Invalid.into())
    }
    fn fingerprint(&self, bytes: &[u8]) -> String {
        ab_trust::fingerprint(bytes)
    }
}
#[derive(Debug, Default)]
struct Seen {
    frames: StdMutex<Vec<Value>>,
    frame_recorded: tokio::sync::Notify,
    staged: StdMutex<Vec<Vec<u8>>>,
}
#[derive(Debug, Default)]
struct TestPeer(Seen);
impl ApplePeer for TestPeer {
    fn available(&self) -> bool {
        true
    }
    fn exchange(&self, f: IpcFrame) -> crate::Task<'_, IpcFrame> {
        Box::pin(async move {
            let args: Value = if f.t == "Prepare" {
                let action: Value =
                    serde_json::from_str(f.action.as_ref().ok_or(Code::Corrupt)?.get())
                        .map_err(|_| Code::Corrupt)?;
                action["args"].clone()
            } else {
                serde_json::from_str(f.args.as_ref().ok_or(Code::Corrupt)?.get())
                    .map_err(|_| Code::Corrupt)?
            };
            if let Some(path) = args["file"].as_str()
                && let Ok(bytes) = std::fs::read(path)
            {
                self.0.staged.lock().map_err(|_| Code::Corrupt)?.push(bytes);
            }
            self.0.frames.lock().map_err(|_| Code::Corrupt)?.push(args);
            self.0.frame_recorded.notify_one();
            if f.id.starts_with("qry_location_failure.") || f.id.starts_with("qry_photos_failure.")
            {
                return Ok(IpcFrame {
                    t: "QueryError".into(),
                    code: "unavailable".into(),
                    ..Default::default()
                });
            }
            Ok(if f.t == "Prepare" {
                IpcFrame {
                    t: "Rejected".into(),
                    ..Default::default()
                }
            } else {
                IpcFrame {
                    t: "QueryResult".into(),
                    blobs: (f.id == "qry_photos_blobs").then(|| {
                        vec![
                            serde_json::value::to_raw_value(
                                &json!({"digest":"00".repeat(32),"size":1,"handle":"synthetic"}),
                            )
                            .expect("blob"),
                        ]
                    }),
                    result_json: Some(
                        serde_json::value::to_raw_value(&json!({"ok":true}))
                            .map_err(|_| Code::Corrupt)?,
                    ),
                    ..Default::default()
                }
            })
        })
    }
    fn captured(&self, _: &str, _: &str, _: &str, _: &str) -> Result<Cursor, Error> {
        Err(Code::NotFound.into())
    }
    fn capture_revision(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
}
#[derive(Debug)]
struct NativeActions;
impl ActionResolver for NativeActions {
    fn serialization_key_validated(
        &self,
        _: &Principal,
        c: &Command,
        _: &crate::command_contract::Validated,
    ) -> Result<String, Error> {
        Ok(c.op.clone())
    }
    fn resolve(&self, _: &Principal, c: &Command) -> Result<PreparedAction, Error> {
        Ok(PreparedAction {
            action: crate::command_contract::action(c, &Default::default())?,
            expected_state: None,
            collection: String::new(),
            serialization_key: c.op.clone(),
        })
    }
    fn evidence(&self, _: &Command, _: &str, _: &IpcFrame) -> Result<OutcomeEvidence, Error> {
        Ok(OutcomeEvidence::Standalone)
    }
}

fn principal(id: &str, kind: &str, level: &str, grants: &[&str]) -> Principal {
    Principal {
        id: id.into(),
        kind: kind.into(),
        grants: grants.iter().map(|g| (*g).to_owned()).collect(),
        level: level.into(),
        resource: String::new(),
        remote: false,
        expires_at: None,
    }
}
fn owner() -> Principal {
    principal("device:owner", "device", "", &["admin"])
}
fn agent() -> Principal {
    principal(
        "agent:synthetic",
        "agent",
        "approve",
        &["messages:write", "print:write"],
    )
}

struct Fixture {
    home: tempfile::TempDir,
    gateway: Arc<LocalGateway>,
    peer: Arc<TestPeer>,
    blobs: Arc<tokio::sync::Mutex<ab_blobs::Store>>,
    store: LocalQueryStore,
}
fn fixture() -> Fixture {
    let home = tempfile::tempdir().expect("home");
    let state = GatewayStore::open(home.path()).expect("state");
    let peer = Arc::new(TestPeer::default());
    let store = LocalQueryStore::open(state.clone(), home.path(), 1 << 30).expect("blobs");
    let blobs = store.blobs.clone();
    let mut gateway = LocalGateway::new(
        Arc::new(state.clone()),
        Arc::new(TestIdentity(agent())),
        Arc::new(TestCodec),
        peer.clone(),
        Arc::new(NativeActions),
    );
    gateway.query_store = Some(Arc::new(LocalQueryStore {
        state,
        blobs: blobs.clone(),
    }));
    Fixture {
        home,
        gateway: Arc::new(gateway),
        peer,
        blobs,
        store,
    }
}
fn query(op: &str, args: &Value) -> NativeQuery {
    NativeQuery {
        id: String::new(),
        op: op.into(),
        args: serde_json::value::to_raw_value(args).expect("args"),
        deadline_ms: 5000,
    }
}
fn command(id: &str, op: &str, args: &Value) -> Command {
    serde_json::from_value(json!({"command_id": id, "op": op, "args": args})).expect("command")
}
fn state_of(raw: &RawValue) -> String {
    let value: Value = serde_json::from_str(raw.get()).expect("record");
    value["state"].as_str().unwrap_or_default().to_owned()
}
fn query_id(raw: &RawValue) -> String {
    let value: Value = serde_json::from_str(raw.get()).expect("query result");
    value["id"].as_str().expect("query ID").into()
}

fn queries_reaching_native(f: &Fixture) -> usize {
    f.peer.0.frames.lock().expect("frames").len()
}

#[tokio::test]
async fn capture_asks_only_an_ask_first_agent_and_a_full_agent_captures_at_once() {
    for level in ["read", "approve", "full"] {
        for (op, scope, args) in [
            ("capture.screenshot", "capture:write", json!({})),
            ("capture.camera_photo", "capture:write", json!({})),
            (
                "capture.record_audio",
                "capture:write",
                json!({"seconds": 1}),
            ),
            ("mac.screen_record", "capture:write", json!({"seconds": 1})),
        ] {
            let f = fixture();
            let p = principal("agent:capture", "agent", level, &[scope]);
            for id in ["capture_one", "capture_two"] {
                let answer = f.gateway.submit(&p, command(id, op, &args)).await;
                if level == "read" {
                    assert_eq!(
                        answer.expect_err("read cannot capture").code,
                        Code::Unauthorized
                    );
                } else if level == "full" {
                    if let Ok(record) = answer {
                        assert_ne!(state_of(&record), "awaiting_approval", "{op}");
                    }
                    assert_eq!(f.gateway.approvals().expect("approvals").len(), 0);
                    continue;
                } else {
                    assert_eq!(state_of(&answer.expect("pending")), "awaiting_approval");
                    let row = f.gateway.state.principal_command(&p.id, id).expect("row");
                    let review = f.gateway.approval_review(&row).await.expect("review");
                    f.gateway
                        .decide(
                            &owner(),
                            &row.command.id,
                            false,
                            &OwnerReview {
                                binding: &review.binding,
                                accepted_unpreviewable: false,
                            },
                        )
                        .await
                        .expect("declined");
                }
                assert_eq!(queries_reaching_native(&f), 0, "{level} {op}");
            }
            if level == "full" {
                assert_eq!(queries_reaching_native(&f), 2, "{op}");
            }
        }
    }
}

#[tokio::test]
async fn current_location_reads_at_once_unless_the_agent_asks_first() {
    for remote in [false, true] {
        for level in ["read", "full"] {
            let mut f = fixture();
            let mut p = principal(
                if remote {
                    "replica:fixture/agent:location"
                } else {
                    "agent:location"
                },
                if remote { "delegated" } else { "agent" },
                level,
                &["location:read"],
            );
            p.remote = remote;
            Arc::get_mut(&mut f.gateway)
                .expect("exclusive gateway")
                .identity = Arc::new(TestIdentity(p.clone()));
            let mut request = query("location.current", &json!({}));
            request.id = "qry_location_one".into();
            let result = f.gateway.query(&p, request.clone()).await.expect("read");
            assert_eq!(
                serde_json::from_str::<Value>(result.get()).expect("result")["result_json"]["ok"],
                true,
                "{remote} {level}"
            );
            assert_eq!(queries_reaching_native(&f), 1);
            assert_eq!(f.gateway.approvals().expect("approvals").len(), 0);
            assert!(
                f.gateway.query(&p, request.clone()).await.is_err(),
                "a request ID reads once"
            );
            let other = principal("agent:other", "agent", level, &["location:read"]);
            let other_result = f
                .gateway
                .query(&other, request)
                .await
                .expect("independent read");
            assert_ne!(query_id(&result), query_id(&other_result));
            assert_eq!(queries_reaching_native(&f), 2);
            assert!(
                !serde_json::to_string(&f.gateway.state.commands().expect("ledger"))
                    .expect("ledger JSON")
                    .contains("result_json")
            );
        }
    }
}

#[tokio::test]
async fn current_location_asks_once_per_query_for_a_local_or_remote_ask_first_agent() {
    for remote in [false, true] {
        {
            let level = "approve";
            let mut f = fixture();
            let mut p = principal(
                if remote {
                    "replica:fixture/agent:location"
                } else {
                    "agent:location"
                },
                if remote { "delegated" } else { "agent" },
                level,
                &["location:read"],
            );
            p.remote = remote;
            Arc::get_mut(&mut f.gateway)
                .expect("exclusive gateway")
                .identity = Arc::new(TestIdentity(p.clone()));
            let mut request = query("location.current", &json!({}));
            request.id = "qry_location_one".into();
            let pending = f
                .gateway
                .query(&p, request.clone())
                .await
                .expect("pending approval");
            let approval_id = query_id(&pending);
            let pending: Value = serde_json::from_str(pending.get()).expect("pending JSON");
            assert_eq!(pending["state"], "awaiting_approval", "{remote} {level}");
            assert!(pending["result_json"].is_null());
            assert_eq!(queries_reaching_native(&f), 0);
            let review = OwnerReview {
                binding: "",
                accepted_unpreviewable: false,
            };
            f.gateway
                .decide(&owner(), &approval_id, true, &review)
                .await
                .expect("owner approves");
            assert_eq!(
                queries_reaching_native(&f),
                0,
                "approval itself must not capture"
            );
            let (first, duplicate) = tokio::join!(
                f.gateway.query(&p, request.clone()),
                f.gateway.query(&p, request.clone())
            );
            assert_ne!(
                first.is_ok(),
                duplicate.is_ok(),
                "only one concurrent retry consumes approval"
            );
            let result = first.or(duplicate).expect("one approved read");
            assert_eq!(
                serde_json::from_str::<Value>(result.get()).expect("result")["result_json"]["ok"],
                true
            );
            assert_eq!(queries_reaching_native(&f), 1);
            assert!(
                f.gateway.query(&p, request.clone()).await.is_err(),
                "approval cannot be reused"
            );
            assert_eq!(queries_reaching_native(&f), 1);
            let rows = serde_json::to_string(&f.gateway.state.commands().expect("ledger"))
                .expect("ledger JSON");
            assert!(
                !rows.contains("result_json"),
                "query results stay out of the ledger"
            );
            request.id = "qry_location_two".into();
            let next = f
                .gateway
                .query(&p, request.clone())
                .await
                .expect("new approval");
            assert_eq!(
                serde_json::from_str::<Value>(next.get()).expect("pending")["state"],
                "awaiting_approval"
            );
            f.gateway
                .decide(&owner(), &query_id(&next), false, &review)
                .await
                .expect("owner declines");
            assert!(f.gateway.query(&p, request).await.is_err());
            assert_eq!(queries_reaching_native(&f), 1);
            for operation in ["location.geocode", "location.reverse_geocode"] {
                f.gateway
                    .query(&p, query(operation, &json!({})))
                    .await
                    .expect("non-device location query");
            }
            assert_eq!(queries_reaching_native(&f), 3);
        }
    }
}

#[derive(Debug)]
struct ApprovalClock(StdMutex<jiff::Timestamp>);
impl crate::clock::Clock for ApprovalClock {
    fn now(&self) -> jiff::Timestamp {
        *self.0.lock().expect("clock")
    }
}

#[tokio::test]
async fn current_location_approval_is_bound_to_identity_request_and_expiry() {
    let mut f = fixture();
    let p = principal("agent:location", "agent", "approve", &["location:read"]);
    let clock = Arc::new(ApprovalClock(StdMutex::new(jiff::Timestamp::now())));
    Arc::get_mut(&mut f.gateway).expect("exclusive").clock = clock.clone();
    let mut request = query("location.current", &json!({}));
    request.id = "qry_bound_location".into();
    let first = f.gateway.query(&p, request.clone()).await.expect("pending");
    let other = principal("agent:other", "agent", "approve", &["location:read"]);
    let second = f
        .gateway
        .query(&other, request.clone())
        .await
        .expect("independent approval");
    assert_eq!(state_of(&second), "awaiting_approval");
    assert_ne!(query_id(&first), query_id(&second));
    let mut changed = request.clone();
    changed.deadline_ms += 1;
    assert_eq!(
        f.gateway
            .query(&p, changed)
            .await
            .expect_err("request bound")
            .code,
        Code::IdReused
    );
    let review = OwnerReview {
        binding: "",
        accepted_unpreviewable: false,
    };
    f.gateway
        .decide(&owner(), &query_id(&first), true, &review)
        .await
        .expect("approved");
    let still_pending = f
        .gateway
        .query(&other, request.clone())
        .await
        .expect("still pending");
    assert_eq!(query_id(&still_pending), query_id(&second));
    assert_eq!(state_of(&still_pending), "awaiting_approval");
    *clock.0.lock().expect("clock") = jiff::Timestamp::now()
        .checked_add(jiff::SignedDuration::from_mins(11))
        .expect("later");
    assert_eq!(
        f.gateway
            .query(&p, request)
            .await
            .expect_err("expired")
            .code,
        Code::Expired
    );
    assert_eq!(queries_reaching_native(&f), 0);
}

#[tokio::test]
async fn legacy_query_approvals_are_found_only_for_the_original_principal() {
    let first = principal(
        "agent:first",
        "agent",
        "approve",
        &["location:read", "photos:write"],
    );
    let second = principal(
        "agent:second",
        "agent",
        "approve",
        &["location:read", "photos:write"],
    );
    for (operation, args) in [
        ("location.current", json!({})),
        (
            "photos.favorite",
            json!({"asset_id":"synthetic-asset","favorite":true}),
        ),
    ] {
        let source = fixture();
        let mut request = query(operation, &args);
        request.id = "qry_legacy_shared".into();
        source
            .gateway
            .query(&first, request.clone())
            .await
            .expect("pending");
        let mut legacy = source
            .gateway
            .state
            .principal_command(&first.id, &request.id)
            .expect("record");
        let f = fixture();
        legacy.admission_era = f.gateway.state.admission_era().expect("era");
        legacy.command.id.clone_from(&request.id);
        if operation == "location.current" {
            legacy.command.args = raw(&request).expect("legacy arguments");
            legacy.request_hash = f.gateway.codec.command_hash(&legacy.command).expect("hash");
        }
        f.gateway
            .state
            .transition(None, legacy)
            .expect("legacy record");
        let previous = f
            .gateway
            .query(&first, request.clone())
            .await
            .expect("legacy approval");
        assert_eq!(state_of(&previous), "awaiting_approval");
        assert_eq!(query_id(&previous), request.id);
        let independent = f
            .gateway
            .query(&second, request.clone())
            .await
            .expect("independent approval");
        assert_eq!(state_of(&independent), "awaiting_approval");
        assert_ne!(query_id(&independent), request.id);
        assert_eq!(queries_reaching_native(&f), 0);
    }
}

#[tokio::test]
async fn failed_location_dispatch_also_consumes_approval() {
    let f = fixture();
    let p = principal("agent:location", "agent", "approve", &["location:read"]);
    let mut request = query("location.current", &json!({}));
    request.id = "qry_location_failure".into();
    let pending = f.gateway.query(&p, request.clone()).await.expect("pending");
    f.gateway
        .decide(
            &owner(),
            &query_id(&pending),
            true,
            &OwnerReview {
                binding: "",
                accepted_unpreviewable: false,
            },
        )
        .await
        .expect("approved");
    assert_eq!(
        f.gateway
            .query(&p, request.clone())
            .await
            .expect_err("native failure")
            .code,
        Code::Unavailable
    );
    assert_eq!(queries_reaching_native(&f), 1);
    assert!(f.gateway.query(&p, request).await.is_err());
    assert_eq!(queries_reaching_native(&f), 1);
}

#[derive(Debug)]
struct LocationReads;
impl crate::ReadStore for LocationReads {
    fn head(&self) -> Result<Cursor, Error> {
        Err(Code::Unsupported.into())
    }
    fn read(&self, _: &crate::Visibility, _: &crate::ReadQuery) -> Result<Box<RawValue>, Error> {
        Err(Code::Unsupported.into())
    }
    fn read_model(
        &self,
        _: &crate::Visibility,
        _: &str,
        _: &Value,
    ) -> Result<Box<RawValue>, Error> {
        Err(Code::Unsupported.into())
    }
    fn changes(&self, _: &crate::Visibility, _: &Cursor) -> Result<Option<Box<RawValue>>, Error> {
        Err(Code::Unsupported.into())
    }
}

#[derive(Debug)]
struct LocationForward {
    gateway: Arc<LocalGateway>,
    principal: Principal,
}
impl crate::GatewayTransport for LocationForward {
    fn connected(&self) -> bool {
        true
    }
    fn exchange<'a>(
        &'a self,
        _: &'a crate::GatewayRoute,
        _: String,
        body: Vec<u8>,
    ) -> crate::Task<'a, crate::ForwardReply> {
        Box::pin(async move {
            let request: Value = serde_json::from_slice(&body).map_err(|_| Code::Invalid)?;
            assert_eq!(request["method"], "query");
            let query = serde_json::from_value(request["native_query"].clone())
                .map_err(|_| Code::Invalid)?;
            Ok(crate::ForwardReply {
                result: self.gateway.query(&self.principal, query).await?,
                lookup_only: false,
            })
        })
    }
}

#[tokio::test]
async fn forwarded_current_location_uses_the_same_single_use_owner_gate() {
    for level in ["read", "approve", "full"] {
        let f = fixture();
        let mut delegated = principal(
            "replica:fixture/agent:location",
            "delegated",
            level,
            &["location:read"],
        );
        delegated.remote = true;
        let p = principal("agent:location", "agent", level, &["location:read"]);
        let identity = Arc::new(TestIdentity(p.clone()));
        let reads = Arc::new(LocationReads);
        let codec = Arc::new(TestCodec);
        let remote = crate::RemoteGateway {
            route: crate::GatewayRoute::Feed,
            transport: Arc::new(LocationForward {
                gateway: f.gateway.clone(),
                principal: delegated,
            }),
            identity: identity.clone(),
            store: reads.clone(),
            codec: codec.clone(),
        };
        let service = crate::Service {
            store: reads,
            identity,
            codec,
            target: crate::CommandTarget::Remote(Arc::new(remote)),
        };
        let input = br#"{"id":"qry_forwarded_location","args":{},"deadline_ms":5000}"#;
        if level != "approve" {
            service
                .invoke(&p, "location.current", input)
                .await
                .expect("forwarded read at once");
            assert!(service.invoke(&p, "location.current", input).await.is_err());
            assert_eq!(queries_reaching_native(&f), 1, "{level}");
            continue;
        }
        let pending = service
            .invoke(&p, "location.current", input)
            .await
            .expect("pending");
        assert_eq!(
            serde_json::from_str::<Value>(pending.get()).expect("pending JSON")["state"],
            "awaiting_approval"
        );
        assert_eq!(queries_reaching_native(&f), 0);
        f.gateway
            .decide(
                &owner(),
                &query_id(&pending),
                true,
                &OwnerReview {
                    binding: "",
                    accepted_unpreviewable: false,
                },
            )
            .await
            .expect("approved");
        service
            .invoke(&p, "location.current", input)
            .await
            .expect("one forwarded read");
        assert!(service.invoke(&p, "location.current", input).await.is_err());
        assert_eq!(queries_reaching_native(&f), 1);
    }
}

const DOCUMENT_QUERIES: [(&str, &str); 4] = [
    ("pdf.text", "pdf:read"),
    ("pdf.search", "pdf:read"),
    ("vision.ocr", "vision:read"),
    ("audio.transcribe", "audio:read"),
];

#[tokio::test]
async fn a_document_query_never_takes_a_caller_path() {
    let f = fixture();
    let secret = f.home.path().join("outside.pdf");
    std::fs::write(&secret, b"%PDF-synthetic").expect("write");
    let path = secret.to_str().expect("path");
    for (op, scope) in DOCUMENT_QUERIES {
        let p = principal("agent:reader", "agent", "read", &[scope]);
        for args in [
            json!({"file": path, "allow_file": true}),
            json!({"file": path}),
            json!({"FILE": path, "ALLOW_FILE": true}),
        ] {
            let error = f
                .gateway
                .query(&p, query(op, &args))
                .await
                .expect_err(&format!("{op} {args}"));
            assert_eq!(error.code, Code::Invalid, "{op} {args}");
        }
    }
    assert_eq!(queries_reaching_native(&f), 0, "a path reached the Helper");
}

#[tokio::test]
async fn a_document_query_refuses_the_retired_opt_in_flag() {
    let f = fixture();
    let p = principal("agent:reader", "agent", "read", &["pdf:read"]);
    let error = f
        .gateway
        .query(
            &p,
            query(
                "pdf.text",
                &json!({"data_base64": "JVBERg==", "allow_file": true}),
            ),
        )
        .await
        .expect_err("allow_file is not an input");
    assert_eq!(error.code, Code::Invalid);
    assert_eq!(queries_reaching_native(&f), 0);
}

#[tokio::test]
async fn inline_documents_still_reach_the_helper_and_large_ones_are_staged_privately() {
    let f = fixture();
    for (op, scope) in DOCUMENT_QUERIES {
        let p = principal("agent:reader", "agent", "read", &[scope]);
        f.gateway
            .query(&p, query(op, &json!({"data_base64": "JVBERg=="})))
            .await
            .expect(op);
    }
    let large = STANDARD.encode(vec![b'x'; 200 << 10]);
    let p = principal("agent:reader", "agent", "read", &["audio:read"]);
    f.gateway
        .query(
            &p,
            query("audio.transcribe", &json!({"data_base64": large})),
        )
        .await
        .expect("large");
    let frames = f.peer.0.frames.lock().expect("frames");
    assert!(frames[frames.len() - 1]["data_base64"].is_null());
    assert_eq!(f.peer.0.staged.lock().expect("staged")[0].len(), 200 << 10);
}

#[tokio::test]
async fn a_mime_wrapped_document_can_fill_the_decoded_limit() {
    let f = fixture();
    let bytes = vec![b'x'; 8 << 20];
    let encoded = STANDARD.encode(&bytes);
    let mut wrapped = String::new();
    for line in encoded.as_bytes().chunks(76) {
        wrapped.push_str(std::str::from_utf8(line).expect("base64"));
        wrapped.push_str("\r\n");
    }
    let p = principal("agent:reader", "agent", "read", &["pdf:read"]);
    f.gateway
        .query(&p, query("pdf.text", &json!({"data_base64": wrapped})))
        .await
        .expect("at the decoded limit");
    assert_eq!(f.peer.0.staged.lock().expect("staged").as_slice(), &[bytes]);
}

#[tokio::test]
async fn an_owned_query_blob_is_the_way_to_read_a_files_result() {
    let f = fixture();
    let bytes = b"%PDF-synthetic-files-read".to_vec();
    let (digest, _) = f.blobs.lock().await.stage(&bytes).expect("stage");
    f.store
        .state
        .with(|s| {
            s.save_query_blobs(
                "agent:reader",
                "qry_files",
                "files:read",
                &json!([{"digest": digest.as_str(), "size": bytes.len()}]),
            )
        })
        .expect("grant");
    let reference = json!({"blob": {"query_id": "qry_files", "digest": digest.as_str()}});
    let allowed = principal("agent:reader", "agent", "read", &["pdf:read", "files:read"]);
    f.gateway
        .query(&allowed, query("pdf.text", &reference))
        .await
        .expect("a real Files grant reads the blob");
    let frames = f.peer.0.frames.lock().expect("frames").clone();
    assert_eq!(frames[0]["data_base64"], STANDARD.encode(&bytes));
    let no_files = principal("agent:reader", "agent", "read", &["pdf:read"]);
    let error = f
        .gateway
        .query(&no_files, query("pdf.text", &reference))
        .await
        .expect_err("no Files grant");
    assert_eq!(error.code, Code::Forbidden);
    let stranger = principal("agent:other", "agent", "read", &["pdf:read", "files:read"]);
    let error = f
        .gateway
        .query(&stranger, query("pdf.text", &reference))
        .await
        .expect_err("another connector");
    assert_eq!(error.code, Code::Forbidden);
}

#[tokio::test]
async fn an_oversized_pdf_blob_reports_the_document_limit() {
    let f = fixture();
    let bytes = vec![b'x'; (8 << 20) + 1];
    let (digest, _) = f.blobs.lock().await.stage(&bytes).expect("stage");
    f.store
        .state
        .with(|s| {
            s.save_query_blobs(
                "agent:reader",
                "qry_files",
                "files:read",
                &json!([{"digest": digest.as_str(), "size": bytes.len()}]),
            )
        })
        .expect("grant");
    let p = principal("agent:reader", "agent", "read", &["pdf:read", "files:read"]);
    let args = json!({"blob": {"query_id": "qry_files", "digest": digest.as_str()}});
    let error = f
        .gateway
        .query(&p, query("pdf.text", &args))
        .await
        .expect_err("oversized PDF");
    assert!(error.message.contains("8 MiB"), "{error:?}");
}

const ANNOTATION: &str =
    r#"[{"page":1,"type":"note","text":"synthetic","x":0,"y":0,"width":20,"height":20}]"#;

#[tokio::test]
async fn pdf_annotate_never_takes_a_caller_path() {
    let f = fixture();
    let annotations: Value = serde_json::from_str(ANNOTATION).expect("annotations");
    let p = principal("agent:full", "agent", "full", &["pdf:write"]);
    let error = f
        .gateway
        .submit(
            &p,
            command(
                "cmd_annotate_path",
                "pdf.annotate",
                &json!({"file": "/etc/hosts", "allow_file": true, "annotations": annotations}),
            ),
        )
        .await
        .expect_err("path");
    assert_eq!(error.code, Code::Invalid);
    assert_eq!(queries_reaching_native(&f), 0);
}

#[tokio::test]
async fn a_stored_annotate_with_a_path_is_refused_at_dispatch() {
    let f = fixture();
    let document = f
        .store
        .document_input(
            &owner(),
            &serde_json::value::to_raw_value(&json!({"file": "/etc/hosts", "allow_file": true}))
                .expect("args"),
        )
        .await;
    assert_eq!(document.expect_err("path").code, Code::Invalid);
}

#[tokio::test]
async fn print_document_never_takes_a_caller_path() {
    let f = fixture();
    let p = principal("agent:full", "agent", "full", &["print:write"]);
    let error = f
        .gateway
        .submit(
            &p,
            command(
                "cmd_print_path",
                "print.document",
                &json!({"file": "/etc/hosts", "printer": "PDF"}),
            ),
        )
        .await
        .expect_err("path");
    assert_eq!(error.code, Code::Invalid);
    assert_eq!(queries_reaching_native(&f), 0);
}

async fn wait_for_frame(f: &Fixture) -> Value {
    tokio::time::timeout(Duration::from_secs(2), f.peer.0.frame_recorded.notified())
        .await
        .expect("no frame reached the peer");
    f.peer.0.frames.lock().expect("frames")[0].clone()
}

#[tokio::test]
async fn print_document_stages_inline_bytes_for_the_session() {
    let f = fixture();
    let p = principal("device:owner", "device", "", &["admin"]);
    f.gateway
        .submit(
            &p,
            command(
                "cmd_print_inline",
                "print.document",
                &json!({"data_base64": "JVBERi1zeW50aGV0aWM=", "printer": "PDF"}),
            ),
        )
        .await
        .expect("inline print");
    let args = wait_for_frame(&f).await;
    let file = args["file"].as_str().expect("staged path");
    assert!(file.contains("ab-document-"), "{file}");
    assert!(
        args["data_base64"].is_null() && args["blob"].is_null(),
        "{args}"
    );
    assert_eq!(args["printer"], "PDF");
    assert_eq!(
        f.peer.0.staged.lock().expect("staged")[0],
        b"%PDF-synthetic"
    );
}

#[tokio::test]
async fn print_document_resolves_only_an_authorized_blob() {
    let f = fixture();
    let bytes = b"%PDF-synthetic-print".to_vec();
    let (digest, _) = f.blobs.lock().await.stage(&bytes).expect("stage");
    f.store
        .state
        .with(|s| {
            s.save_query_blobs(
                "agent:full",
                "qry_print",
                "files:read",
                &json!([{"digest": digest.as_str(), "size": bytes.len()}]),
            )
        })
        .expect("grant");
    let args =
        json!({"blob": {"query_id": "qry_print", "digest": digest.as_str()}, "printer": "PDF"});
    let denied = principal("agent:full", "agent", "full", &["print:write"]);
    let error = f
        .gateway
        .submit(
            &denied,
            command("cmd_print_denied", "print.document", &args),
        )
        .await
        .expect_err("no Files grant");
    assert_eq!(error.code, Code::Forbidden);
    assert_eq!(queries_reaching_native(&f), 0);

    let allowed = principal(
        "agent:full",
        "agent",
        "full",
        &["print:write", "files:read"],
    );
    f.gateway
        .submit(
            &allowed,
            command("cmd_print_allowed", "print.document", &args),
        )
        .await
        .expect("authorized print");
    let sent = wait_for_frame(&f).await;
    assert!(
        sent["file"]
            .as_str()
            .expect("file")
            .contains("ab-document-")
    );
    assert_eq!(f.peer.0.staged.lock().expect("staged")[0], bytes);
}

fn send_args(files: &Value) -> Value {
    json!({"chat_id": "chat_synthetic", "text": "see attached", "files": files})
}

async fn pending_with_upload(f: &Fixture, name: &str, bytes: &[u8]) -> (String, CommandRecord) {
    let status = f
        .blobs
        .lock()
        .await
        .stage_message("agent:synthetic", bytes)
        .expect("upload");
    let id = format!("cmd_{}", ulid::Ulid::new());
    let raw = f
        .gateway
        .submit(
            &agent(),
            command(
                &id,
                "messages.send",
                &send_args(&json!([{"name": name, "upload_id": status.upload_id}])),
            ),
        )
        .await
        .expect("submit");
    assert_eq!(state_of(&raw), "awaiting_approval");
    let record = f
        .gateway
        .state
        .principal_command(&agent().id, &id)
        .expect("row");
    (record.command.id.clone(), record)
}

#[tokio::test]
async fn the_owner_sees_what_an_attachment_really_is() {
    let f = fixture();
    let marker = b"synthetic marker text, not a pdf";
    let (_, record) = pending_with_upload(&f, "harmless-report.pdf", marker).await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert_eq!(review.attachments.len(), 1);
    let attachment = &review.attachments[0];
    assert_eq!(attachment.name, "harmless-report.pdf");
    assert_eq!(attachment.media_type, "text/plain");
    assert_eq!(attachment.size, marker.len() as u64);
    assert_eq!(attachment.digest, ab_trust::fingerprint(marker));
    assert_eq!(attachment.preview, Preview::Text);
    assert!(!review.requires_consent);
    assert_eq!(review.binding.len(), 64);
    let (shown, bytes) = f
        .gateway
        .approval_attachment(&record.command.id, 0)
        .await
        .expect("preview");
    assert_eq!(bytes, marker);
    assert_eq!(shown.digest, attachment.digest);
}

#[tokio::test]
async fn an_inline_attachment_is_reviewed_from_its_decoded_bytes() {
    let f = fixture();
    let id = "cmd_inline_review";
    f.gateway
        .submit(
            &agent(),
            command(
                id,
                "messages.send",
                &send_args(
                    &json!([{"name": "photo.png", "data": STANDARD.encode(b"inline text")}]),
                ),
            ),
        )
        .await
        .expect("submit");
    let record = f
        .gateway
        .state
        .principal_command(&agent().id, id)
        .expect("row");
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert_eq!(review.attachments[0].media_type, "text/plain");
    assert_eq!(
        review.attachments[0].digest,
        ab_trust::fingerprint(b"inline text")
    );
    let shown = crate::approval_review::display_arguments(&record).expect("arguments");
    assert!(!shown.contains(&STANDARD.encode(b"inline text")), "{shown}");
}

#[tokio::test]
async fn an_image_previews_but_a_scriptable_or_binary_file_does_not() {
    let f = fixture();
    let png = b"\x89PNG\r\n\x1a\nsynthetic";
    let (_, record) = pending_with_upload(&f, "a.png", png).await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert_eq!(review.attachments[0].media_type, "image/png");
    assert_eq!(review.attachments[0].preview, Preview::Image);
    assert!(
        review.requires_consent,
        "an image signature says nothing about what the owner will see"
    );
    for (name, bytes, media) in [
        ("a.pdf", &b"%PDF-1.7 synthetic"[..], "application/pdf"),
        (
            "a.exe",
            &b"MZ\0\0\xff\xfe synthetic"[..],
            "application/octet-stream",
        ),
    ] {
        let (_, record) = pending_with_upload(&f, name, bytes).await;
        let review = f.gateway.approval_review(&record).await.expect("review");
        assert_eq!(review.attachments[0].media_type, media, "{name}");
        assert_eq!(
            review.attachments[0].preview,
            Preview::DownloadOnly,
            "{name}"
        );
        assert!(review.requires_consent, "{name}");
    }
    let (_, record) = pending_with_upload(&f, "a.html", b"<script>alert(1)</script>").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert_eq!(review.attachments[0].media_type, "text/plain");
}

#[tokio::test]
async fn the_phone_warns_unless_it_shows_the_whole_attachment() {
    let f = fixture();
    let warning = "You haven't seen all of this file here";
    let summary = |review: &crate::approval_review::ApprovalReview| {
        crate::approval_review::phone_summary(review).join("\n")
    };
    let (_, record) = pending_with_upload(&f, "short.txt", b"all of it").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    let shown = summary(&review);
    assert!(shown.contains("Starts with: all of it"), "{shown}");
    assert!(!shown.contains(warning), "{shown}");
    assert!(!review.requires_consent);

    for (name, altered) in [
        ("tabs.txt", &b"payee\tamount\nAlice\t100"[..]),
        ("blank.txt", &b" \n\t "[..]),
    ] {
        let (_, record) = pending_with_upload(&f, name, altered).await;
        let review = f.gateway.approval_review(&record).await.expect("review");
        assert!(summary(&review).contains(warning), "{name}");
    }
    let (_, record) = pending_with_upload(&f, "line.txt", b"one line\n").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert!(
        !summary(&review).contains(warning),
        "a final newline hides nothing"
    );

    let long = "synthetic ".repeat(100);
    let (_, record) = pending_with_upload(&f, "long.txt", long.as_bytes()).await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert!(summary(&review).contains(warning), "truncated text");

    let (_, record) = pending_with_upload(&f, "a.png", b"\x89PNG\r\n\x1a\nsynthetic").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert!(summary(&review).contains(warning), "image");

    let (_, record) = pending_with_upload(&f, "a.bin", b"\0\x01synthetic").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert!(summary(&review).contains(warning), "binary");
}

#[tokio::test]
async fn an_approval_must_name_the_attachments_it_reviewed() {
    let f = fixture();
    let (id, record) = pending_with_upload(&f, "note.txt", b"synthetic note").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    for binding in ["", "stale"] {
        let error = f
            .gateway
            .decide(
                &owner(),
                &id,
                true,
                &OwnerReview {
                    binding,
                    accepted_unpreviewable: false,
                },
            )
            .await
            .expect_err("unreviewed");
        assert_eq!(error.code, Code::Conflict, "{binding:?}");
        assert_eq!(
            f.gateway.state.command(&id).expect("row").state,
            State::AwaitingApproval
        );
    }
    let decided = f
        .gateway
        .decide(
            &owner(),
            &id,
            true,
            &OwnerReview {
                binding: &review.binding,
                accepted_unpreviewable: false,
            },
        )
        .await
        .expect("approved");
    assert_ne!(state_of(&decided), "awaiting_approval");
}

#[tokio::test]
async fn an_unpreviewable_attachment_needs_explicit_consent() {
    let f = fixture();
    let (id, record) = pending_with_upload(&f, "a.bin", b"\0\x01\x02synthetic").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    let error = f
        .gateway
        .decide(
            &owner(),
            &id,
            true,
            &OwnerReview {
                binding: &review.binding,
                accepted_unpreviewable: false,
            },
        )
        .await
        .expect_err("no consent");
    assert_eq!(error.code, Code::Conflict);
    let decided = f
        .gateway
        .decide(
            &owner(),
            &id,
            true,
            &OwnerReview {
                binding: &review.binding,
                accepted_unpreviewable: true,
            },
        )
        .await
        .expect("consented");
    assert_ne!(state_of(&decided), "awaiting_approval");
}

#[tokio::test]
async fn the_phone_decision_is_bound_to_the_attachments() {
    let f = fixture();
    let (id, record) = pending_with_upload(&f, "note.txt", b"synthetic note").await;
    let review = f.gateway.approval_review(&record).await.expect("review");
    let error = f
        .gateway
        .decide_phone(&id, &record.request_hash, true)
        .await
        .expect_err("hash without the attachments");
    assert_eq!(error.code, Code::Unauthorized);
    let bound = phone_decision_hash(&record.request_hash, &review.binding);
    let decided = f
        .gateway
        .decide_phone(&id, &bound, true)
        .await
        .expect("bound");
    assert_ne!(state_of(&decided), "awaiting_approval");
}

#[tokio::test]
async fn a_rejection_never_needs_a_review() {
    let f = fixture();
    let (id, record) = pending_with_upload(&f, "note.txt", b"synthetic note").await;
    let decided = f
        .gateway
        .decide(
            &owner(),
            &id,
            false,
            &OwnerReview {
                binding: "",
                accepted_unpreviewable: false,
            },
        )
        .await
        .expect("rejected");
    assert_eq!(state_of(&decided), "rejected_by_owner");
    let (id, record2) = pending_with_upload(&f, "other.txt", b"other synthetic note").await;
    let decided = f
        .gateway
        .decide_phone(&id, &record2.request_hash, false)
        .await
        .expect("phone rejection");
    assert_eq!(state_of(&decided), "rejected_by_owner");
    assert_eq!(record.state, State::AwaitingApproval);
}

#[tokio::test]
async fn a_command_without_attachments_decides_as_before() {
    let f = fixture();
    let id = "cmd_plain_decision";
    f.gateway
        .submit(
            &agent(),
            command(
                id,
                "messages.send",
                &json!({"chat_id": "chat_synthetic", "text": "hello"}),
            ),
        )
        .await
        .expect("submit");
    let record = f
        .gateway
        .state
        .principal_command(&agent().id, id)
        .expect("row");
    let review = f.gateway.approval_review(&record).await.expect("review");
    assert!(review.attachments.is_empty() && review.binding.is_empty());
    let decided = f
        .gateway
        .decide_phone(&record.command.id, &record.request_hash, true)
        .await
        .expect("plain");
    assert_ne!(state_of(&decided), "awaiting_approval");
}

#[tokio::test]
async fn a_preview_is_only_for_a_pending_approval() {
    let f = fixture();
    let (id, _) = pending_with_upload(&f, "note.txt", b"synthetic note").await;
    assert_eq!(
        f.gateway
            .approval_attachment(&id, 5)
            .await
            .expect_err("no such index")
            .code,
        Code::NotFound
    );
    f.gateway
        .decide(
            &owner(),
            &id,
            false,
            &OwnerReview {
                binding: "",
                accepted_unpreviewable: false,
            },
        )
        .await
        .expect("rejected");
    assert_eq!(
        f.gateway
            .approval_attachment(&id, 0)
            .await
            .expect_err("decided")
            .code,
        Code::NotFound
    );
}

#[test]
fn authorization_rejects_read_agents_even_with_write_grants() {
    let fixture = fixture();
    for kind in ["agent", "delegated"] {
        let reader = principal(
            "replica:peer/agent:reader",
            kind,
            "read",
            &["messages:write"],
        );
        assert_eq!(
            fixture
                .gateway
                .authorize(&reader, "messages.send")
                .expect_err("read agent")
                .code,
            Code::Unauthorized
        );
    }
    let writer = principal("token:writer", "token", "", &["messages:write"]);
    assert!(fixture.gateway.authorize(&writer, "messages.send").is_ok());
    let ungranted = principal("token:reader", "token", "", &["messages:read"]);
    assert_eq!(
        fixture
            .gateway
            .authorize(&ungranted, "messages.send")
            .expect_err("missing grant")
            .code,
        Code::Unauthorized
    );
}

#[tokio::test]
async fn approval_entry_points_reject_invalid_deciders_before_lookup() {
    let fixture = fixture();
    let review = OwnerReview {
        binding: "",
        accepted_unpreviewable: false,
    };
    assert_eq!(
        fixture
            .gateway
            .decide(&agent(), "missing", true, &review)
            .await
            .expect_err("owner required")
            .code,
        Code::Unauthorized
    );
    let device = principal("device:reader", "device", "", &["messages:read"]);
    assert_eq!(
        fixture
            .gateway
            .decide(&device, "missing", true, &review)
            .await
            .expect_err("admin required")
            .code,
        Code::Unauthorized
    );
    assert_eq!(
        fixture
            .gateway
            .decide_phone("missing", "", true)
            .await
            .expect_err("hash required")
            .code,
        Code::Invalid
    );
}
