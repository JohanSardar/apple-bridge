use super::{Code, Error};

const PERMISSION_PANES: &[(&str, &str, &str)] = &[
    ("calendar", "Calendar", "Calendars"),
    ("reminders", "Reminders", "Reminders"),
    ("contacts", "Contacts", "Contacts"),
    ("photos", "Photos", "Photos"),
    ("location", "Location Services", "Location Services"),
    ("notes", "Full Disk Access", "Full Disk Access"),
    ("mail", "Full Disk Access", "Full Disk Access"),
    ("messages", "Full Disk Access", "Full Disk Access"),
    ("speech", "Speech Recognition", "Speech Recognition"),
    ("audio", "Speech Recognition", "Speech Recognition"),
];

pub(super) fn source_name(operation: &str) -> String {
    let prefix = operation.split('.').next().unwrap_or(operation);
    match prefix {
        "pdf" => "PDF".into(),
        "mac" => "the Mac".into(),
        "helper" => "the Helper".into(),
        "screen_time" => "Screen Time".into(),
        _ => {
            let mut chars = prefix.chars();
            chars.next().map_or_else(
                || "the Mac".into(),
                |first| first.to_uppercase().chain(chars).collect(),
            )
        }
    }
}

pub(super) fn valid_reason(reason: &str) -> bool {
    !reason.is_empty()
        && reason.len() <= 160
        && reason
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

fn detail(rest: &str) -> String {
    match rest.rsplit_once(':') {
        Some((domain, code)) if !domain.is_empty() && !code.is_empty() => {
            format!("{domain} error {code}")
        }
        _ if rest.is_empty() => "no error code".into(),
        _ => rest.into(),
    }
}

fn permission(operation: &str) -> String {
    let prefix = operation.split('.').next().unwrap_or(operation);
    let (name, pane) = PERMISSION_PANES
        .iter()
        .find(|(source, _, _)| *source == prefix)
        .map_or_else(
            || (source_name(operation), String::new()),
            |(_, name, pane)| ((*name).to_owned(), (*pane).to_owned()),
        );
    if pane.is_empty() {
        format!(
            "{name} permission is not allowed for Apple Bridge on this Mac, so {operation} cannot read it. Run bridge permissions guide to grant it. Other sources still work."
        )
    } else {
        format!(
            "{name} permission is not allowed for Apple Bridge on this Mac, so {operation} cannot read it. Run bridge permissions guide, or enable Apple Bridge in System Settings > Privacy & Security > {pane}. Other sources still work."
        )
    }
}

const FIXED_CAUSES: &[(&str, &str, bool)] = &[
    (
        "disk_full",
        "The Mac is low on disk space, so it cannot keep a temporary copy of this file. Apple Bridge keeps at least 2 GB free while downloading. Free up space on the Mac, then retry.",
        false,
    ),
    (
        "transfer_capacity",
        "Photos is already running the most downloads Apple Bridge allows at once. Read each open transfer to the end and call photos.release on it, or wait for one to finish, then retry.",
        true,
    ),
    (
        "max_bytes_exceeded",
        "This file is larger than the request's max_bytes. Retry with a larger max_bytes (up to 64 GiB), or use rendition display for a smaller copy.",
        false,
    ),
    (
        "display_too_large",
        "Photos could not make a display JPEG small enough for max_bytes. Retry with a larger max_bytes, or fetch the original instead.",
        false,
    ),
    (
        "resource_missing",
        "Photos has no file for this resource on the Mac or in iCloud. Choose another resource_index from photos.get, or use rendition display.",
        false,
    ),
    (
        "resource_unsupported",
        "Photos cannot deliver this resource for this item. Choose another resource_index from photos.get, or use rendition display.",
        false,
    ),
    (
        "resource_changed",
        "The photo changed since photos.get returned its resource_key. Call photos.get again and use the current resource_key.",
        false,
    ),
    (
        "resource_index",
        "resource_index is past the end of this item's resources. Use an index from photos.get.",
        false,
    ),
    (
        "no_original",
        "This item has no original photo, video or audio file. Choose a resource_index from photos.get, or use rendition display.",
        false,
    ),
    (
        "empty_resource",
        "Photos returned an empty file for this resource. Retry once; if it is still empty, choose another resource_index from photos.get or use rendition display.",
        true,
    ),
    (
        "image_unavailable",
        "Photos returned no image for this item and gave no error. Retry once with network_access set to true; if it still fails, open the item in the Photos app on the Mac.",
        true,
    ),
    (
        "asset_not_found",
        "No photo or video in the Photos library has this asset_id; it may have been deleted. Get current IDs from photos_find or photos.search.",
        false,
    ),
    (
        "asset_missing",
        "No photo or video in the Photos library has this asset_id; it may have been deleted. Get current IDs from photos_find or photos.search.",
        false,
    ),
    (
        "asset_removed",
        "The photo or video for this transfer was deleted from the Photos library while it was downloading. The transfer was dropped.",
        false,
    ),
    (
        "transfer_expired",
        "This transfer_id is unknown or expired. A transfer ends after 120 seconds without a read, after it fails, or after photos.release. Start a new transfer with asset_id.",
        false,
    ),
    (
        "transfer_failed",
        "This transfer failed earlier and gave no further cause. Start a new transfer with asset_id.",
        false,
    ),
    (
        "library_offline",
        "The Photos library is on a drive that is not connected. Reconnect the drive that holds the Photos library, then retry.",
        false,
    ),
    (
        "library_busy",
        "Photos is switching or upgrading its library. Wait until the Photos app finishes, then retry.",
        true,
    ),
    (
        "query_id_in_use",
        "Another query with this ID is still running on the Mac. Use a new query ID or wait for the first one to finish.",
        true,
    ),
    (
        "document_empty",
        "The file or data given to this read is empty. Pass a non-empty file or data_base64.",
        false,
    ),
    (
        "document_too_large",
        "The file or data given to this read is larger than 8 MiB, the most the Mac reads at once. Pass a smaller file, or split it.",
        false,
    ),
    (
        "pdf_unreadable",
        "The file is not a PDF the Mac can open; it may be damaged or another format. Check the file, or convert it to PDF first.",
        false,
    ),
    (
        "pdf_locked",
        "The PDF is password-protected, so the Mac cannot read its text. Pass an unlocked copy.",
        false,
    ),
    (
        "pdf_too_long",
        "The PDF has more than 1000 pages, the most the Mac reads at once. Split it and read the parts.",
        false,
    ),
    (
        "pdf_text_too_long",
        "The PDF has more than 200,000 bytes of text, the most the Mac returns at once. Split it and read the parts, or use pdf.search.",
        false,
    ),
    (
        "image_unreadable",
        "The file is not an image the Mac can open; it may be damaged or another format. Pass a PNG, JPEG, HEIC or TIFF image.",
        false,
    ),
    (
        "image_too_large",
        "The image is larger than 16000 pixels on a side or 40 megapixels in total, the most the Mac reads. Pass a smaller image.",
        false,
    ),
    (
        "audio_unreadable",
        "The file is not audio the Mac can open; it may be damaged or another format. Pass a WAV, M4A, MP3 or CAF file.",
        false,
    ),
    (
        "audio_too_long",
        "The audio is longer than 120 seconds, the most the Mac transcribes at once. Split it and send the parts.",
        false,
    ),
    (
        "busy",
        "The Mac is already running the most requests of this kind it allows at once. Wait a few seconds, then retry.",
        true,
    ),
    (
        "throttled",
        "Apple Maps is limiting requests from this Mac right now. Wait a minute, then retry.",
        true,
    ),
    (
        "no_results",
        "Apple Maps found no place matching this request. Check the spelling or try a broader search.",
        false,
    ),
    (
        "no_route",
        "Apple Maps found no route between these places for this mode of travel. Try another mode or nearby places.",
        false,
    ),
    (
        "offset_past_end",
        "offset is past the end of this transfer. Use an offset at or below the size the transfer returned.",
        false,
    ),
];

fn from_reason(operation: &str, slug: &str, rest: &str) -> Option<(String, bool)> {
    let source = source_name(operation);
    Some(match slug {
        "icloud_network_required" => (
            format!(
                "This {} original is stored in iCloud and is not downloaded to the Mac, and the request did not allow network access. Retry with network_access set to true so Photos downloads it from iCloud.",
                if operation.starts_with("photos.") {
                    "photo or video"
                } else {
                    "item's"
                }
            ),
            false,
        ),
        "icloud_network" => (
            format!(
                "Photos could not download this original from iCloud because of a network error ({}). Check that the Mac is online and that iCloud Photos is syncing, then retry.",
                detail(rest)
            ),
            true,
        ),
        "icloud_failed" => (
            format!(
                "Photos could not download this original from iCloud ({}). Check that the Mac is signed in to iCloud with iCloud Photos turned on and is online, then retry. If it keeps failing for this item, open it once in the Photos app on the Mac.",
                detail(rest)
            ),
            true,
        ),
        "network" => (
            format!(
                "{source} on the Mac could not reach the network ({}). Check the Mac's internet connection, then retry.",
                detail(rest)
            ),
            true,
        ),
        "interrupted" => (
            format!(
                "{source} on the Mac stopped this request before it finished, usually because the Helper was restarting or the request was cancelled. Retry."
            ),
            true,
        ),
        "permission_denied" => (permission(operation), false),
        "temporary_storage" => (
            format!(
                "Apple Bridge could not create or write its private temporary file for this download on the Mac ({}). Check that the Mac has free disk space and a writable temporary folder, then retry.",
                detail(rest)
            ),
            true,
        ),
        "file_permission" => (
            format!(
                "macOS denied Apple Bridge access to a file {operation} needs ({}). Grant Apple Bridge access with bridge permissions guide, then retry.",
                detail(rest)
            ),
            false,
        ),
        "file_missing" => (
            format!(
                "A file {operation} needs is missing on the Mac ({}). Check the path or get a current one, then retry.",
                detail(rest)
            ),
            false,
        ),
        "service_failed" => (
            format!(
                "Apple's servers for {source} failed to answer ({}). Retry in a minute.",
                detail(rest)
            ),
            true,
        ),
        "framework" => (
            format!(
                "{source} on the Mac failed while running {operation} with Apple's {}. Retry once; if it repeats, tell the owner this exact error.",
                detail(rest)
            ),
            false,
        ),
        _ => {
            return FIXED_CAUSES
                .iter()
                .find(|(name, _, _)| *name == slug)
                .map(|(_, message, retryable)| ((*message).to_owned(), *retryable));
        }
    })
}

fn from_code(operation: &str, code: &str) -> (String, bool) {
    let source = source_name(operation);
    match code {
        "forbidden" => (permission(operation), false),
        "unavailable" => (
            format!(
                "{source} on the Mac could not complete {operation} and reported no specific cause. The Helper is connected. Call apple_status to check that {source} is ready, then retry once; if it fails again, tell the owner."
            ),
            false,
        ),
        "invalid" => (
            format!("{source} on the Mac rejected the arguments for {operation}."),
            false,
        ),
        "unsupported" => (
            format!("{source} on the Mac cannot do {operation} for this item."),
            false,
        ),
        "conflict" => (
            format!("{source} changed while {operation} ran. Read it again, then retry."),
            false,
        ),
        "expired" => (
            format!(
                "The earlier result, cursor or transfer that this {operation} call refers to has expired on the Mac. Run the read that produced it again."
            ),
            false,
        ),
        "capacity" => (
            format!(
                "{source} on the Mac is already running as much work as it allows at once. Wait a little, then retry."
            ),
            true,
        ),
        "deadline" => (
            format!(
                "{source} on the Mac did not finish {operation} before the request's deadline. Retry, or ask for less at once."
            ),
            true,
        ),
        "capability_unproven" => (
            format!("{operation} has not been proven to work on this Mac yet."),
            false,
        ),
        "not_found" => (
            format!("{source} on the Mac has no record matching this request."),
            false,
        ),
        "too_large" => (
            "The result is too large for one response. Ask for less, such as a smaller page, a shorter range or a smaller chunk.".to_owned(),
            false,
        ),
        _ => (
            format!("{source} on the Mac failed to run {operation} ({code})."),
            false,
        ),
    }
}

pub(super) fn native_failure(operation: &str, code: &str, reason: &str) -> Result<Error, Error> {
    let location = operation == "location.current";
    let (message, retryable) = match (location, code) {
        (true, "forbidden") => (
            "Location Services permission is not allowed. Run bridge permissions guide, or enable Apple Bridge in System Settings > Privacy & Security > Location Services. Other sources still work.".to_owned(),
            false,
        ),
        (true, "unavailable") if reason.is_empty() => (
            "No current location fix is available on this Mac. Check that Location Services is enabled and try again.".to_owned(),
            false,
        ),
        (_, "forbidden") if operation.starts_with("photos.") && reason.is_empty() => (
            "Photos permission is not allowed. Run bridge permissions guide and choose the optional Photos step. Other sources still work.".to_owned(),
            false,
        ),
        _ => {
            let (slug, rest) = reason.split_once(':').unwrap_or((reason, ""));
            valid_reason(reason)
                .then(|| from_reason(operation, slug, rest))
                .flatten()
                .unwrap_or_else(|| from_code(operation, code))
        }
    };
    serde_json::from_value(serde_json::json!({
        "code": code,
        "message": message,
        "retryable": retryable,
    }))
    .map_err(|_| Code::Corrupt.into())
}
