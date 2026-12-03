use crate::{
    Cursor, Error, raw,
    server::{FrozenSnapshot, GatewayState},
};
use ab_state::{Gateway, State};
use ab_trust::{
    Visibility,
    wire::messages::{Batch, FeedFrame},
};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Debug)]
pub struct StateAdapter(pub Arc<Mutex<State<Gateway>>>);
impl StateAdapter {
    fn lock(&self) -> Result<MutexGuard<'_, State<Gateway>>, Error> {
        self.0
            .lock()
            .map_err(|_| Error::State("gateway state mutex poisoned".into()))
    }
}
fn storage(error: ab_state::Error) -> Error {
    match error {
        ab_state::Error::Contract(code) => Error::Contract(code),
        other => Error::Storage(other),
    }
}
#[derive(Debug)]
pub struct Snapshot {
    state: StateAdapter,
    frozen: ab_state::FrozenSnapshot,
    records: Vec<Box<serde_json::value::RawValue>>,
    begin: FeedFrame,
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        blocking(|| {
            if let Ok(mut state) = self.state.lock() {
                let _ = state.close_snapshot(&self.frozen.id);
            }
        });
    }
}
impl FrozenSnapshot for Snapshot {
    fn begin(&self) -> FeedFrame {
        self.begin.clone()
    }
    fn records(&self) -> &[Box<serde_json::value::RawValue>] {
        &self.records
    }
    fn cursor(&self) -> Cursor {
        self.frozen.cursor.clone().into()
    }
    fn renew(&mut self) -> Result<(), Error> {
        self.state
            .lock()?
            .renew_snapshot(&self.frozen.id)
            .map_err(storage)
    }
}
impl GatewayState for StateAdapter {
    type Snapshot = Snapshot;
    type Changes = ab_state::Changes;
    fn head(&self) -> Result<Cursor, Error> {
        blocking(|| self.lock()?.head().map(Into::into).map_err(storage))
    }
    fn retention_floor(&self) -> Result<u64, Error> {
        blocking(|| self.lock()?.retention_floor().map_err(storage))
    }
    fn freeze_snapshot(
        &mut self,
        visibility: &Visibility,
        revision: u64,
    ) -> Result<Snapshot, Error> {
        blocking(|| {
            let frozen = self
                .lock()?
                .freeze_snapshot(&visibility.to_map(), revision)
                .map_err(storage)?;
            let result = (|| {
                let records = frozen.records.iter().map(raw).collect::<Result<_, _>>()?;
                let begin = FeedFrame {
                    t: "SnapshotBegin".into(),
                    id: frozen.id.clone(),
                    s: frozen.cursor.sequence,
                    count: i64::try_from(frozen.count).map_err(|_| Error::Invalid)?,
                    digest: frozen.digest.clone(),
                    expires_at: ab_trust::wire::gojson::GoTime::parse(&frozen.expires_at)
                        .map_err(|_| Error::Invalid)?,
                    ..FeedFrame::default()
                };
                Ok((records, begin))
            })();
            match result {
                Ok((records, begin)) => Ok(Snapshot {
                    state: self.clone(),
                    frozen,
                    records,
                    begin,
                }),
                Err(error) => {
                    self.lock()?.close_snapshot(&frozen.id).map_err(storage)?;
                    Err(error)
                }
            }
        })
    }
    fn changes(
        &mut self,
        visibility: &Visibility,
        cursor: Cursor,
        atomic: bool,
    ) -> Result<ab_state::Changes, Error> {
        blocking(|| {
            let cursor = ab_state::Cursor {
                epoch: cursor.epoch,
                subscription_revision: cursor.subscription_revision,
                sequence: cursor.sequence,
            };
            let state = self.lock()?;
            if atomic {
                state.feed_changes(visibility.to_map(), cursor)
            } else {
                state.legacy_changes(visibility.to_map(), cursor)
            }
            .map_err(storage)
        })
    }
    fn next_changes(&mut self, iterator: &mut ab_state::Changes) -> Result<Option<Batch>, Error> {
        blocking(|| self.lock()?.next_changes(iterator).map_err(storage))
    }
    fn blob_grant(
        &self,
        visibility: &Visibility,
        digest: &ab_blobs::Digest,
    ) -> Result<ab_blobs::RecordGrant, Error> {
        blocking(|| {
            let state = self.lock()?;
            let records = state
                .records_referencing_blob(&visibility.to_map(), digest.as_str())
                .map_err(storage)?;
            for record in records {
                let grant = ab_blobs::RecordGrant::from_record(visibility, &record)?;
                if grant.allows(digest) {
                    return Ok(grant);
                }
            }
            Err(Error::Invalid)
        })
    }
}

fn blocking<T>(work: impl FnOnce() -> T) -> T {
    if tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}
#[derive(Debug)]
pub struct ProtectionAdapter(pub Arc<tokio::sync::Mutex<ab_blobs::Store>>);
impl ab_state::BlobProtection for ProtectionAdapter {
    fn delta(&self, references: &ab_state::ReferenceSet, committed: bool) -> ab_state::Result<()> {
        self.protect(references, |store, updates| {
            store.update_protection(updates, committed)
        })
    }

    fn reconcile(&self, references: &ab_state::ReferenceSet) -> ab_state::Result<()> {
        self.protect(references, ab_blobs::Store::reconcile_protection)
    }
}

impl ProtectionAdapter {
    fn protect(
        &self,
        references: &ab_state::ReferenceSet,
        update: impl FnOnce(
            &mut ab_blobs::Store,
            &std::collections::BTreeMap<String, Vec<ab_blobs::Reference>>,
        ) -> Result<(), ab_blobs::Error>,
    ) -> ab_state::Result<()> {
        let updates = references
            .iter()
            .map(|(owner, refs)| {
                Ok((
                    owner.clone(),
                    refs.iter()
                        .cloned()
                        .map(serde_json::from_value)
                        .collect::<Result<Vec<ab_blobs::Reference>, _>>()?,
                ))
            })
            .collect::<ab_state::Result<std::collections::BTreeMap<_, _>>>()?;
        blocking(|| update(&mut self.0.blocking_lock(), &updates)).map_err(|error| match error {
            ab_blobs::Error::Io(error) => ab_state::Error::Io(error),
            ab_blobs::Error::Sqlite(error) => ab_state::Error::Sqlite(error),
            _ => ab_state::Error::Contract(ab_trust::domain::ErrorCode::Unavailable),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_blobs::{Reference, Store};
    use serde_json::json;

    #[test]
    fn restart_reconciles_stale_blob_owners_and_keeps_live_queries()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let mut store = Store::open(home.path(), 0)?;
        let (abandoned, _) = store.stage(b"stale capture")?;
        store.update_protection(
            &[(
                "transaction:interrupted".into(),
                vec![Reference {
                    digest: abandoned.as_str().into(),
                    ..Reference::default()
                }],
            )]
            .into_iter()
            .collect(),
            true,
        )?;
        let (live, pin) = store.stage(b"live query")?;
        let store = Arc::new(tokio::sync::Mutex::new(store));
        let mut state = ab_state::State::<ab_state::Gateway>::open(home.path())?;
        state.set_blob_protection(Arc::new(ProtectionAdapter(store.clone())))?;
        state.save_query_blobs(
            "agent:fixture",
            "query_fixture",
            "notes:read",
            &json!([{"digest":live.as_str(), "size":10}]),
        )?;
        store.blocking_lock().release_pin(&pin)?;
        drop(state);
        drop(store);

        let mut store = Store::open(home.path(), 0)?;
        let now = jiff::Timestamp::now();
        assert_eq!(store.gc(now, 0)?, 1);
        assert!(!store.entries().contains_key(abandoned.as_str()));
        assert!(store.entries().contains_key(live.as_str()));
        Ok(())
    }
}
