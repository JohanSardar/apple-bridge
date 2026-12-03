use crate::{ErrorCode, ReadPage, Result, Visibility};
use rusqlite::{Connection, functions::FunctionFlags, named_params};
use serde_json::{Value, json};

pub(crate) fn register(db: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_DIRECTONLY;
    db.create_scalar_function("mail_date", 1, flags, |context| {
        Ok(context
            .get::<Option<String>>(0)?
            .and_then(|raw| raw.parse::<jiff::Timestamp>().ok())
            .map(|timestamp| format!("{timestamp:.9}")))
    })?;
    db.create_scalar_function("mail_lower", 1, flags, |context| {
        Ok(context
            .get::<Option<String>>(0)?
            .map(|raw| raw.to_lowercase()))
    })?;
    Ok(())
}

pub(crate) fn list(db: &Connection, visibility: &Visibility, query: &Value) -> Result<Value> {
    if visibility.get("mail") != Some(&true) {
        return Err(crate::Error::MissingScope("mail:read"));
    }
    let page = ReadPage::parse(query)?;
    let limit = query["limit"].as_i64().unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(ErrorCode::Invalid.into());
    }
    let offset = i64::try_from(page.offset).unwrap_or(i64::MAX);
    let unread = query["unread"].as_bool();
    let mailbox = query["mailbox"].as_str().map(str::to_lowercase);
    let sender = query["from"].as_str().map(str::to_lowercase);
    let mut statement = db.prepare_cached(
        r"WITH candidates AS MATERIALIZED (
            SELECT id,
                coalesce(mail_date(payload ->> '$.data.received_at'),mail_date(payload ->> '$.data.sent_at')) AS date
            FROM records
            WHERE collection='mail.message' AND source='mail' AND deleted=0
                AND (:unread IS NULL OR (payload ->> '$.data.read' = 0) = :unread)
                AND (:sender IS NULL OR instr(mail_lower(payload ->> '$.data.from'),:sender)>0)
                AND (:mailbox IS NULL OR EXISTS (
                    SELECT 1 FROM json_each(records.payload,'$.data.mailbox_ids') AS item
                    LEFT JOIN records AS box
                        ON box.collection='mail.mailbox' AND box.source='mail' AND box.deleted=0
                        AND box.id=coalesce((
                            SELECT record_id FROM aliases
                            WHERE source='mail' AND collection='mail.mailbox' AND native_key=item.value
                                AND generation=(SELECT generation FROM checkpoints WHERE source='mail')
                        ),item.value)
                    WHERE mail_lower(item.value)=:mailbox OR mail_lower(box.id)=:mailbox
                        OR mail_lower(box.payload ->> '$.data.name')=:mailbox
                ))
        ), matched AS MATERIALIZED (
            SELECT id,date FROM candidates
            WHERE (:since IS NULL OR date>=:since) AND (:until IS NULL OR date<:until)
        ), page AS (
            SELECT id,date FROM matched ORDER BY date DESC,id LIMIT :limit OFFSET :offset
        )
        SELECT total,page.id,page.date,message.payload ->> '$.data.subject',
            message.payload ->> '$.data.from',message.payload ->> '$.data.read',
            message.payload ->> '$.data.has_attachments',substr(message.payload ->> '$.data.snippet',1,160),
            (SELECT coalesce(box.payload ->> '$.data.name',item.value)
                FROM json_each(message.payload,'$.data.mailbox_ids') AS item
                LEFT JOIN records AS box
                    ON box.collection='mail.mailbox' AND box.source='mail' AND box.deleted=0
                    AND box.id=coalesce((
                        SELECT record_id FROM aliases
                        WHERE source='mail' AND collection='mail.mailbox' AND native_key=item.value
                            AND generation=(SELECT generation FROM checkpoints WHERE source='mail')
                    ),item.value)
                WHERE :mailbox IS NULL OR mail_lower(item.value)=:mailbox OR mail_lower(box.id)=:mailbox
                    OR mail_lower(box.payload ->> '$.data.name')=:mailbox
                ORDER BY item.key LIMIT 1)
        FROM (SELECT count(*) AS total FROM matched)
        LEFT JOIN page ON true
        LEFT JOIN records AS message ON message.collection='mail.message' AND message.id=page.id
        ORDER BY page.date DESC,page.id",
    )?;
    let mut rows = statement.query(named_params! {
        ":unread": unread, ":mailbox": mailbox, ":sender": sender,
        ":since": query["since"].as_str(), ":until": query["until"].as_str(),
        ":limit": limit, ":offset": offset,
    })?;
    let mut items = Vec::new();
    let mut total = 0;
    while let Some(row) = rows.next()? {
        total = row.get::<_, i64>(0)?;
        if let Some(id) = row.get::<_, Option<String>>(1)? {
            items.push(json!({
                "id": id,
                "date": row.get::<_, Option<String>>(2)?,
                "subject": row.get::<_, Option<String>>(3)?,
                "from": row.get::<_, Option<String>>(4)?,
                "unread": row.get::<_, Option<bool>>(5)?.map(|read| !read),
                "has_attachments": row.get::<_, Option<bool>>(6)?,
                "snippet": row.get::<_, Option<String>>(7)?,
                "mailbox": row.get::<_, Option<String>>(8)?,
            }));
        }
    }
    Ok(json!({"items": items,"total":total}))
}
