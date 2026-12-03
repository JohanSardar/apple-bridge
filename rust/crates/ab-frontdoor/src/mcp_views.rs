use crate::{
    mcp_answer::{self, DEFAULT_ITEMS, Window, page, paged, short},
    mcp_check::{Problem, from_error, mac_zone},
    mcp_facade::{Call, Step, compact, flag, text},
};
use ab_catalog::AgentOperation;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

const OVERDUE_TOP: usize = 3;
const NOTE_PREVIEW: usize = 64;
const UPCOMING_TOP: usize = 5;
const UPCOMING_DAYS: i64 = 7;
const REMINDER_SCAN_PAGE_SIZE: usize = 1000;
const VIEWS: &[&str] = &["due_today", "overdue", "upcoming"];

pub(crate) fn read_window(input: &Map<String, Value>, arguments: &Map<String, Value>) -> Window {
    let mut scope = input.clone();
    if !scope.contains_key("limit")
        && let Some(limit) = arguments.get("limit").filter(|l| l.is_u64())
    {
        scope.insert("limit".into(), limit.clone());
    }
    mcp_answer::window(&scope, DEFAULT_ITEMS)
}

pub(crate) fn model_window(
    operation: &AgentOperation,
    input: &Map<String, Value>,
    arguments: &Map<String, Value>,
) -> Option<Window> {
    let model_paged = matches!(operation.name.as_str(), "calendar.agenda" | "notes.list")
        || operation.name == "reminders.items" && text(arguments, "smart") != Some("today");
    (model_paged
        && (!flag(input, "verbose") || input.contains_key("offset") || input.contains_key("limit")))
    .then(|| read_window(input, arguments))
}

pub(crate) fn model_page(raw: &Value, returned: usize, window: Window, narrow: &str) -> Value {
    let fetched = raw["records"].as_array().map_or(returned, Vec::len);
    let end = window.offset.saturating_add(fetched);
    let upstream = mcp_answer::upstream_cursor(raw);
    let total = raw["count"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| upstream.is_none().then_some(end));
    let next = if returned < fetched {
        Some(json!({"offset": window.offset.saturating_add(returned)}))
    } else {
        upstream
    };
    let mut page = mcp_answer::cursor_page(returned, next, total, narrow);
    if total.is_none() {
        page["total"] = json!(format!("more than {end}"));
    } else if raw["count"].is_null() && returned == 0 && window.offset > 0 {
        page["total"] = json!(format!("at most {}", window.offset));
    }
    if window.offset > 0 {
        page["offset"] = json!(window.offset);
    }
    page
}

fn due_day(data: &Value, zone: &jiff::tz::TimeZone) -> Option<jiff::civil::Date> {
    let due = data["due"].as_str()?;
    if due.len() == 10 {
        return due.parse().ok();
    }
    due.parse::<jiff::Timestamp>()
        .ok()
        .map(|at| at.to_zoned(zone.clone()).date())
}

fn mail_bound(raw: &str, zone: &jiff::tz::TimeZone) -> Option<jiff::Timestamp> {
    if let Ok(timestamp) = raw.parse() {
        return Some(timestamp);
    }
    let local = if raw.len() == 10 {
        raw.parse::<jiff::civil::Date>().ok()?.at(0, 0, 0, 0)
    } else {
        raw.parse::<jiff::civil::DateTime>().ok()?
    };
    local
        .to_zoned(zone.clone())
        .ok()
        .map(|zoned| zoned.timestamp())
}

impl Call<'_> {
    pub(crate) async fn mail_list(
        &self,
        operation: &AgentOperation,
        input: &Map<String, Value>,
        mut arguments: Map<String, Value>,
    ) -> Step<Value> {
        let zone = jiff::tz::TimeZone::get(&mac_zone()).unwrap_or(jiff::tz::TimeZone::UTC);
        let mut bounds = [None; 2];
        for (key, bound) in ["since", "until"].into_iter().zip(&mut bounds) {
            if let Some(raw) = arguments.get(key).and_then(Value::as_str) {
                let timestamp = mail_bound(raw.trim(), &zone).ok_or_else(|| {
                    Problem::new("invalid", "give a date or timestamp")
                        .operation(&operation.public)
                        .field(key)
                        .expected(json!("YYYY-MM-DD or an RFC 3339 timestamp"))
                })?;
                arguments.insert(key.into(), json!(format!("{timestamp:.9}")));
                *bound = Some(timestamp);
            }
        }
        if let [Some(since), Some(until)] = bounds
            && since >= until
        {
            return Err(Problem::new("invalid", "until must be after since")
                .operation(&operation.public)
                .field("until"));
        }
        let status = self
            .invoke(self.operation("sources.status")?, &json!({}))
            .await?;
        if let Some(problem) = crate::mcp_facade::source_problem(&status, "mail") {
            return Err(problem.operation(&operation.public));
        }
        let offset = input
            .get("offset")
            .or_else(|| arguments.get("offset"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        arguments.insert("offset".into(), json!(offset));
        let result = self
            .frontdoor
            .service
            .list_mail(self.principal, &Value::Object(arguments))
            .map_err(|error| from_error(&error, Some(operation), self.principal))?;
        let mut items = result["items"]
            .as_array()
            .cloned()
            .ok_or_else(|| Problem::new("corrupt", "mail returned no items"))?;
        let total = result["total"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| Problem::new("corrupt", "mail returned no count"))?;
        for item in &mut items {
            if let Some(date) = item["date"]
                .as_str()
                .and_then(|date| date.parse::<jiff::Timestamp>().ok())
            {
                item["date"] = json!(date.to_string());
                item["received_at_local"] = json!(
                    date.to_zoned(zone.clone())
                        .strftime("%Y-%m-%dT%H:%M:%S%:z")
                        .to_string()
                );
            }
            if let Some(fields) = input.get("fields").and_then(Value::as_array)
                && let Some(card) = item.as_object_mut()
            {
                card.retain(|key, _| key == "id" || fields.iter().any(|field| field == key));
            }
            *item = mcp_answer::list_item(item);
        }
        let end = offset.saturating_add(items.len() as u64);
        let next = (end < total as u64).then(|| json!({"offset":end}));
        let mut page = mcp_answer::cursor_page(
            items.len(),
            next,
            Some(total),
            "Filter by unread, mailbox, from, since or until.",
        );
        if offset > 0 {
            page["offset"] = json!(offset);
        }
        Ok(json!({"items":items,"page":page}))
    }

    pub(crate) fn check_view(operation: &AgentOperation, input: &Map<String, Value>) -> Step<()> {
        let Some(view) = input.get("view") else {
            return Ok(());
        };
        let smart_today = input
            .get("arguments")
            .is_some_and(|arguments| arguments["smart"] == "today");
        if operation.name != "reminders.items"
            || !smart_today
            || !view.as_str().is_some_and(|v| VIEWS.contains(&v))
        {
            return Err(Problem::new("invalid", "view only splits reminders.list with smart today")
                .field("view")
                .expected(json!({"view": VIEWS, "with": {"operation": "reminders.list", "arguments": {"smart": "today"}}})));
        }
        Ok(())
    }

    pub(crate) async fn check_empty_read(&self, operation: &str, raw: &Value) -> Step<()> {
        let source = match operation {
            "notes.list" if section_items(raw, "notes").next().is_none() => "notes",
            "reminders.items" if reminder_records(raw).next().is_none() => "reminders",
            "calendar.agenda" if raw["records"].as_array().is_some_and(Vec::is_empty) => "calendar",
            "calendar.range" if raw["events"].as_array().is_some_and(Vec::is_empty) => "calendar",
            _ => return Ok(()),
        };
        self.require_ready(source).await
    }

    pub(crate) async fn agent_view(
        &self,
        operation: &AgentOperation,
        arguments: &Map<String, Value>,
        raw: &Value,
        shaped: Value,
        input: &Map<String, Value>,
    ) -> Step<Value> {
        let mut window = read_window(input, arguments);
        if operation.name == "reminders.items"
            && input.contains_key("view")
            && !input.contains_key("limit")
        {
            window.limit = mcp_answer::MAX_ITEMS;
        }
        let narrow = "Pass narrower arguments; apple_describe lists them.";
        if operation.name == "calendar.agenda" {
            let mut value = shaped;
            let records = value["records"].as_array_mut();
            let returned = records.map_or(0, |records| {
                for record in records.iter_mut() {
                    *record = mcp_answer::list_item(record);
                }
                records.len()
            });
            value["page"] = model_page(raw, returned, window, narrow);
            return Ok(value);
        }
        let shape = if input.contains_key("fields") {
            if model_window(operation, input, arguments).is_some() {
                let returned = if operation.name == "notes.list" {
                    section_items(raw, "notes").count()
                } else {
                    reminder_records(raw).count()
                };
                let mut value = shaped;
                value["page"] = model_page(raw, returned, window, narrow);
                return Ok(value);
            }
            ""
        } else {
            operation.name.as_str()
        };
        match shape {
            "notes.list" => Ok(notes_view(raw, window)),
            "replica.status" => Ok(replica_view(raw)),
            "reminders.items" => {
                let names = self.list_names().await;
                if arguments.get("smart").and_then(Value::as_str) == Some("today") {
                    self.today_view(arguments, raw, &names, window, input).await
                } else {
                    let items: Vec<_> = reminder_records(raw)
                        .map(|(section, item)| reminder_card(section, item, &names))
                        .collect();
                    let page = model_page(
                        raw,
                        items.len(),
                        window,
                        "Pass list for one list, smart for a smart list, or tag.",
                    );
                    Ok(
                        json!({"reminders": items, "page": page, "next": "Change one with apple_change, passing its id and version as expected_version."}),
                    )
                }
            }
            _ => {
                let mut value = shaped;
                paged(
                    &mut value,
                    window,
                    narrow,
                    mcp_answer::upstream_cursor(raw).as_ref(),
                );
                Ok(value)
            }
        }
    }

    async fn list_names(&self) -> HashMap<String, String> {
        self.quiet("reminders.lists", json!({"time_zone": mac_zone()}))
            .await
            .map(|lists| {
                lists["lists"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| {
                        Some((
                            entry["list"]["id"].as_str()?.to_owned(),
                            entry["list"]["data"]["title"].as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn today_view(
        &self,
        arguments: &Map<String, Value>,
        raw: &Value,
        names: &HashMap<String, String>,
        window: Window,
        input: &Map<String, Value>,
    ) -> Step<Value> {
        let zone = arguments
            .get("time_zone")
            .and_then(Value::as_str)
            .and_then(|name| jiff::tz::TimeZone::get(name).ok())
            .unwrap_or(jiff::tz::TimeZone::UTC);
        let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
        let view = text(input, "view");
        let mut due_today = Vec::new();
        let mut overdue = Vec::new();
        if view != Some("upcoming") {
            self.visit_reminder_pages(arguments, raw, |section, item| {
                match due_day(&item["reminder"]["data"], &zone) {
                    Some(day) if day < today => {
                        if view != Some("due_today") {
                            overdue.push((day, reminder_card(section, item, names)));
                        }
                    }
                    _ if view != Some("overdue") => {
                        due_today.push(reminder_card(section, item, names));
                    }
                    _ => {}
                }
            })
            .await?;
        }
        overdue.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let overdue: Vec<Value> = overdue.into_iter().map(|(_, card)| card).collect();
        let mut upcoming = Vec::new();
        if view.is_none_or(|view| view == "upcoming") {
            let mut scheduled = arguments.clone();
            scheduled.insert("smart".into(), json!("scheduled"));
            let found;
            let first = if view.is_none() {
                found = self
                    .invoke(
                        self.operation("reminders.items")?,
                        &Value::Object(scheduled.clone()),
                    )
                    .await?;
                &found
            } else {
                raw
            };
            let last = today
                .checked_add(jiff::Span::new().days(UPCOMING_DAYS))
                .unwrap_or(today);
            self.visit_reminder_pages(&scheduled, first, |section, item| {
                if let Some(day) = due_day(&item["reminder"]["data"], &zone)
                    && day > today
                    && day <= last
                {
                    upcoming.push((day, reminder_card(section, item, names)));
                }
            })
            .await?;
        }
        upcoming.sort_by_key(|entry| entry.0);
        let upcoming: Vec<Value> = upcoming.into_iter().map(|(_, card)| card).collect();
        let call = |view: &str| json!({"tool": "apple_read", "arguments": {"operation": "reminders.list", "arguments": arguments, "view": view}});
        if let Some(view) = view {
            let chosen = match view {
                "overdue" => overdue,
                "upcoming" => upcoming,
                _ => due_today,
            };
            if chosen.len() <= window.offset {
                self.require_ready("reminders").await?;
            }
            let (items, page) = page(chosen, window, "Pass view due_today, overdue, or upcoming.");
            return Ok(
                json!({"date": today.to_string(), "view": view, "reminders": items, "page": page}),
            );
        }
        if due_today.is_empty() && overdue.is_empty() && upcoming.is_empty() {
            self.require_ready("reminders").await?;
        }
        let overdue_count = overdue.len();
        let upcoming_count = upcoming.len();
        let (due_today, due_page) = page(
            due_today,
            window,
            "Pass view overdue or upcoming for those lists.",
        );
        let mut value = json!({
            "date": today.to_string(),
            "due_today": {"reminders": due_today, "page": due_page},
            "overdue": {"count": overdue_count, "top": overdue.into_iter().take(OVERDUE_TOP).collect::<Vec<_>>()},
            "upcoming": {"days": UPCOMING_DAYS, "count": upcoming_count, "top": upcoming.into_iter().take(UPCOMING_TOP).collect::<Vec<_>>()},
            "next": "Complete one with apple_change reminders.complete, passing its id and version as expected_version.",
        });
        if overdue_count > OVERDUE_TOP {
            value["overdue"]["show_all"] = call("overdue");
        }
        if upcoming_count > UPCOMING_TOP {
            value["upcoming"]["show_all"] = call("upcoming");
        }
        Ok(value)
    }

    async fn visit_reminder_pages(
        &self,
        arguments: &Map<String, Value>,
        first: &Value,
        mut visit: impl FnMut(&Value, &Value) + Send,
    ) -> Step<()> {
        let operation = self.operation("reminders.items")?;
        let mut arguments = Value::Object(arguments.clone());
        arguments["limit"] = json!(REMINDER_SCAN_PAGE_SIZE);
        let mut next = first["next_offset"].as_u64();
        for (section, item) in reminder_records(first) {
            visit(section, item);
        }
        while let Some(offset) = next {
            arguments["offset"] = json!(offset);
            let raw = self.invoke(operation, &arguments).await?;
            for (section, item) in reminder_records(&raw) {
                visit(section, item);
            }
            next = raw["next_offset"].as_u64();
        }
        Ok(())
    }
}

fn section_items<'a>(raw: &'a Value, key: &'a str) -> impl Iterator<Item = &'a Value> {
    raw["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(move |section| section[key].as_array().into_iter().flatten())
}

fn reminder_records(raw: &Value) -> impl Iterator<Item = (&Value, &Value)> {
    raw["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|section| {
            section["items"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(move |item| reminder_tree(section, item))
        })
}

fn reminder_tree<'a>(
    section: &'a Value,
    root: &'a Value,
) -> impl Iterator<Item = (&'a Value, &'a Value)> {
    let mut items = vec![root];
    std::iter::from_fn(move || {
        let item = items.pop()?;
        if let Some(subtasks) = item["subtasks"].as_array() {
            items.extend(subtasks.iter().rev());
        }
        Some((section, item))
    })
}

fn reminder_card(section: &Value, item: &Value, names: &HashMap<String, String>) -> Value {
    let record = compact(&item["reminder"], false, None);
    let data = &record["data"];
    let list = data["list_id"].as_str().unwrap_or_default();
    let mut card = json!({
        "id": record["id"],
        "version": record["version"],
        "title": data["title"],
        "due": data["due"],
        "due_local": data["due_local"],
        "list": names.get(list).map_or_else(|| json!(list), |name| json!(name)),
        "section": section["section"]["title"].as_str().filter(|t| !t.is_empty()),
        "notes": data["notes"].as_str().filter(|n| !n.is_empty()).map(short),
    });
    if data["priority"].as_u64().is_some_and(|p| p > 0) {
        card["priority"] = data["priority"].clone();
    }
    for flag in ["flagged", "completed"] {
        if data[flag] == true {
            card[flag] = json!(true);
        }
    }
    if let Some(count) = item["subtasks"].as_array().map(Vec::len).filter(|n| *n > 0) {
        card["subtasks"] = json!(count);
    }
    if let Some(fields) = card.as_object_mut() {
        fields.retain(|_, v| !v.is_null());
    }
    card
}

fn replica_view(raw: &Value) -> Value {
    let mut replica = raw["replica"].clone();
    if let Some(blobs) = replica["blobs"].as_object_mut()
        && let Some(Value::Object(entries)) = blobs.remove("entries")
    {
        let mut counts = std::collections::BTreeMap::<&str, usize>::from([
            ("failed", 0),
            ("missing", 0),
            ("offloaded", 0),
            ("over_cap", 0),
            ("pending", 0),
            ("present", 0),
        ]);
        for state in entries.values().filter_map(|entry| entry["state"].as_str()) {
            *counts.entry(state).or_default() += 1;
        }
        blobs.insert("counts".into(), json!(counts));
    }
    json!({"replica": replica})
}

fn notes_view(raw: &Value, window: Window) -> Value {
    let folders: Vec<Value> = raw["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["recently_deleted"] != true)
        .map(|f| json!({"id": f["folder"]["id"], "title": f["folder"]["data"]["title"], "count": f["count"]}))
        .collect();
    let names: HashMap<&str, &str> = raw["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            Some((
                f["folder"]["id"].as_str()?,
                f["folder"]["data"]["title"].as_str()?,
            ))
        })
        .collect();
    let notes: Vec<Value> = raw["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|section| {
            let names = &names;
            section["notes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |item| {
                    let record = &item["note"];
                    let data = &record["data"];
                    let folder = data["folder_id"].as_str().unwrap_or_default();
                    let mut card = json!({
                        "id": record["id"],
                        "version": record["version"],
                        "title": data["title"].as_str().map(short),
                        "folder": names.get(folder).copied().unwrap_or(folder),
                        "modified_at": data["modified_at"],
                        "preview": item["preview"].as_str().filter(|p| !p.is_empty()).map(|p| mcp_answer::clip(p.trim(), NOTE_PREVIEW).0),
                    });
                    for flag in ["pinned", "locked"] {
                        if data[flag] == true || item[flag] == true {
                            card[flag] = json!(true);
                        }
                    }
                    if let Some(fields) = card.as_object_mut() {
                        fields.retain(|_, v| !v.is_null());
                    }
                    card
                })
        })
        .collect();
    let page = model_page(
        raw,
        notes.len(),
        window,
        "Pass folder (a fld_ ID from folders) for one folder, or find words with apple_search sources notes.",
    );
    let (folders, folder_page) = mcp_answer::page(
        folders,
        Window {
            offset: 0,
            limit: mcp_answer::MAX_ITEMS,
        },
        "Folders are listed in full up to 100.",
    );
    json!({
        "notes": notes,
        "page": page,
        "folders": folders,
        "folders_page": folder_page,
        "next": "Read one note's full text with apple_read notes.get and its id.",
    })
}

pub(crate) fn search_card(record: &Value) -> Value {
    let record = compact(record, false, None);
    let data = &record["data"];
    let first = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| data[*key].as_str().filter(|v| !v.trim().is_empty()))
            .map(str::to_owned)
    };
    let mut card = json!({
        "id": record["id"],
        "version": record["version"],
        "title": first(&["title", "subject", "name", "display_name", "file_name"]),
        "from": data["from"],
        "when": first(&["modified_at", "received_at", "sent_at", "start", "due", "created_at", "date"]),
        "preview": first(&["snippet", "preview", "plain_text", "text", "transcript", "notes", "body", "location", "url", "path"]).map(|text| short(&text)),
    });
    if let Some(fields) = card.as_object_mut() {
        fields.retain(|_, v| !v.is_null());
    }
    card
}

pub(crate) fn contact_card(record: &Value) -> Value {
    let data = &record["data"];
    let values = |key: &str| -> Option<Vec<Value>> {
        let found: Vec<Value> = data[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let value = entry["value"].as_str().or_else(|| entry.as_str())?;
                Some(match entry["label"].as_str().filter(|l| !l.is_empty()) {
                    Some(label) => json!({"label": label, "value": value}),
                    None => json!({"value": value}),
                })
            })
            .collect();
        (!found.is_empty()).then_some(found)
    };
    let name = ["given_name", "middle_name", "family_name"]
        .iter()
        .filter_map(|key| data[*key].as_str().filter(|v| !v.trim().is_empty()))
        .collect::<Vec<_>>()
        .join(" ");
    let mut card = json!({
        "id": record["id"],
        "version": record["version"],
        "name": (!name.is_empty()).then_some(name),
        "nickname": data["nickname"],
        "organization": data["organization"],
        "job_title": data["job_title"],
        "phones": values("phones"),
        "emails": values("emails"),
        "birthday": data["birthday"],
    });
    if let Some(fields) = card.as_object_mut() {
        fields.retain(|_, v| !v.is_null() && v.as_str() != Some(""));
    }
    card
}

pub(crate) fn chat_card(summary: &Value) -> Value {
    let mut card = summary.clone();
    if let Some(fields) = card.as_object_mut() {
        if let Some(everyone) = fields
            .remove("participants")
            .as_ref()
            .and_then(Value::as_array)
            && summary["group"] == true
        {
            fields
                .entry("participant_count")
                .or_insert_with(|| json!(everyone.len()));
        }
        if let Some(last) = fields
            .get_mut("last_message")
            .and_then(Value::as_object_mut)
        {
            let preview = last.remove("preview").unwrap_or_default();
            last.remove("id");
            last.remove("sender_handle_id");
            if last.get("service") == summary.get("service") {
                last.remove("service");
            }
            if let Some(text) = preview["text"].as_str() {
                last.insert("text".into(), json!(text));
            }
            if let Some(kind) = preview["kind"].as_str().filter(|k| *k != "text") {
                last.insert("kind".into(), json!(kind));
            }
            if let Some(reaction) = preview.get("reaction").filter(|r| !r.is_null()) {
                last.insert("reaction".into(), reaction.clone());
            }
        }
    }
    card
}
