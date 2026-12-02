use super::{
    Code, Duration, Error, IpcFrame, LocalGateway, NativeQuery, Principal, RawValue, Value,
    descriptor_for, json, raw, valid_command_id,
};

const QUERIES_PER_SECOND: u32 = 100;

impl LocalGateway {
    #[allow(clippy::too_many_lines)]
    pub async fn query(
        &self,
        principal: &Principal,
        mut query: NativeQuery,
    ) -> Result<Box<RawValue>, Error> {
        let descriptor = descriptor_for(&query.op)?;
        if descriptor.kind != ab_catalog::OperationKind::Query {
            return Err(Code::Unsupported.into());
        }
        let principal = self.identity.current(principal)?;
        principal.require_explicit_scope(&descriptor.scope)?;
        if principal.is_agent() && principal.level == "read" && descriptor.scope.ends_with(":write")
        {
            return Err(Code::Forbidden.into());
        }
        let mut args: Value = serde_json::from_str(query.args.get()).map_err(|_| Code::Invalid)?;
        if !super::photos::continues_transfer(&query.op, &args) {
            self.admit_query(&principal.id)?;
        }
        super::photos::validate(&query, &args)?;
        if super::photos::defaults_to_network(&query.op, &args) {
            args["network_access"] = Value::Bool(true);
            query.args = raw(&args)?;
        }
        if query.op == "helper.version" && !args.as_object().is_some_and(serde_json::Map::is_empty)
        {
            return Err(Code::Invalid.into());
        }
        if query.id.is_empty() {
            query.id = format!("qry_{}", ulid::Ulid::new());
        }
        if !valid_command_id(&query.id)
            || !query.id.starts_with("qry_")
            || query.id.len() <= 4
            || query.deadline_ms > 60000
        {
            return Err(Code::Invalid.into());
        }
        if query.deadline_ms == 0 {
            query.deadline_ms = crate::default_query_deadline_ms(&query.op);
        }
        if query.op == "location.current"
            && !args.as_object().is_some_and(serde_json::Map::is_empty)
        {
            return Err(Code::Invalid.into());
        }
        if let Some(pending) = self.location_approval(&principal, &mut query).await? {
            return Ok(pending);
        }
        let id = query.id.clone();
        let operation = query.op.clone();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(query.deadline_ms);
        let mut audit = crate::query_audit::AuditGuard::new(
            self.query_audit.clone(),
            &principal,
            &query.id,
            &query.op,
            query.args.get().len(),
            deadline,
        );
        let result = self
            .route_query(
                &principal,
                query,
                &descriptor.scope,
                deadline,
                &mut audit.stats,
            )
            .await;
        let finished = self.finish_location(&principal, &id, &operation, result.as_deref().ok());
        let recorded = audit.finish();
        if super::photos::mutation(&operation)
            && (result.is_err() || finished.is_err() || recorded.is_err())
        {
            return Err(Code::Indeterminate.into());
        }
        finished?;
        match (result, recorded) {
            (Ok(_), Err(error)) => Err(error),
            (result, _) => result,
        }
    }
    fn admit_query(&self, principal: &str) -> Result<(), Error> {
        const WINDOW: Duration = Duration::from_secs(1);
        let mut rates = self.query_rates.lock().map_err(|_| Code::Unavailable)?;
        rates.retain(|_, (at, _)| at.elapsed() < WINDOW);
        let (started, count) = rates
            .entry(principal.to_owned())
            .or_insert((std::time::Instant::now(), 0));
        if *count >= QUERIES_PER_SECOND {
            let wait = WINDOW
                .saturating_sub(started.elapsed())
                .max(Duration::from_millis(1));
            let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(1000);
            return Err(Error {
                message: format!(
                    "more than {QUERIES_PER_SECOND} queries in one second; retry after {wait_ms} ms"
                ),
                retry_after_ms: Some(wait_ms),
                ..Code::RateLimited.into()
            });
        }
        *count += 1;
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    pub(super) async fn route_query(
        &self,
        principal: &Principal,
        mut query: NativeQuery,
        scope: &str,
        deadline: tokio::time::Instant,
        audit: &mut crate::QueryAudit,
    ) -> Result<Box<RawValue>, Error> {
        let args: Value = serde_json::from_str(query.args.get()).map_err(|_| Code::Invalid)?;
        let photos = query.op.starts_with("photos.");
        if photos {
            let mut args = args.clone();
            args.as_object_mut()
                .ok_or(Code::Invalid)?
                .insert("_principal".into(), Value::String(principal.id.clone()));
            args.as_object_mut()
                .ok_or(Code::Invalid)?
                .insert("_request".into(), Value::String(query.id.clone()));
            query.args = raw(&args)?;
        }
        let document = if matches!(
            query.op.as_str(),
            "vision.ocr" | "pdf.text" | "pdf.search" | "audio.transcribe"
        ) {
            audit.argument_bytes = 0;
            let store = self.query_store.as_ref().ok_or(Code::Unavailable)?;
            Some(
                tokio::time::timeout_at(deadline, store.document_input(principal, &query.args))
                    .await
                    .map_err(|_| Code::Deadline)??,
            )
        } else {
            None
        };
        if let Some(document) = &document {
            query.args = document.args.clone();
            audit.argument_bytes = query.args.get().len();
        }
        if query.op == "mail.body" {
            query.args = self
                .query_store
                .as_ref()
                .ok_or(Code::Unavailable)?
                .mail_args(principal, &args)?;
            audit.argument_bytes = query.args.get().len();
        }
        let operation = query.op.clone();
        let frame = tokio::time::timeout_at(
            deadline,
            self.peer.exchange(IpcFrame {
                t: "Query".into(),
                id: query.id.clone(),
                op: query.op,
                args: Some(query.args),
                deadline_ms: i64::try_from(query.deadline_ms).map_err(|_| Code::Invalid)?,
                ..IpcFrame::default()
            }),
        )
        .await
        .map_err(|_| Code::Deadline)??;
        if frame.t == "QueryError" {
            return Err(super::query_causes::native_failure(
                &operation,
                &frame.code,
                &frame.reason,
            )?);
        }
        if frame.t != "QueryResult"
            || frame.result_json.is_none()
            || frame
                .result_json
                .as_ref()
                .is_some_and(|value| value.get().len() > 1 << 20)
            || frame.blobs.as_ref().is_some_and(|value| value.len() > 16)
        {
            return Err(Code::Corrupt.into());
        }
        if photos && frame.blobs.as_ref().is_some_and(|blobs| !blobs.is_empty()) {
            return Err(Code::Corrupt.into());
        }
        audit.result_bytes = frame
            .result_json
            .as_ref()
            .map_or(0, |value| value.get().len());
        audit.blob_bytes = frame
            .blobs
            .as_ref()
            .into_iter()
            .flatten()
            .filter_map(|b| serde_json::from_str::<Value>(b.get()).ok())
            .filter_map(|b| b["size"].as_i64())
            .sum();
        let mut blobs: Vec<Value> = frame
            .blobs
            .unwrap_or_default()
            .into_iter()
            .map(|b| serde_json::from_str(b.get()).map_err(|_| Code::Corrupt))
            .collect::<Result<_, _>>()?;
        if !blobs.is_empty() {
            let store = self.query_store.as_ref().ok_or(Code::Corrupt)?;
            tokio::time::timeout_at(
                deadline,
                store.hydrate(
                    self.peer.as_ref(),
                    &crate::QueryBlobContext {
                        principal,
                        id: &query.id,
                        scope,
                        max_size: 64 << 20,
                        session: crate::peer::PeerSession(frame.owner_fence),
                    },
                    &mut blobs,
                ),
            )
            .await
            .map_err(|_| Code::Deadline)??;
        }
        raw(&json!({"id": query.id, "result_json": frame.result_json, "blobs": blobs}))
    }
}
