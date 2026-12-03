use super::{
    Arc, Frontdoor, HashMap, Path, PathRejection, Principal, Query, QueryRejection, Response,
    State, StatusCode, extraction_problem, header, http_problem, problem,
};
use axum::body::Body;
use std::io::SeekFrom;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub(super) async fn blob(
    State(frontdoor): State<Arc<Frontdoor>>,
    digest: Result<Path<String>, PathRejection>,
    query: Result<Query<HashMap<String, String>>, QueryRejection>,
    axum::Extension(principal): axum::Extension<Principal>,
    headers: axum::http::HeaderMap,
) -> Response {
    let digest = match digest {
        Ok(Path(digest)) => digest,
        Err(rejection) => return extraction_problem(rejection.status()),
    };
    let query = match query {
        Ok(Query(query)) => query,
        Err(rejection) => return extraction_problem(rejection.status()),
    };
    let Some(record) = query.get("record").filter(|record| !record.is_empty()) else {
        return http_problem(
            StatusCode::BAD_REQUEST,
            "invalid",
            "record is required",
            false,
        );
    };
    match open_blob(&frontdoor, &principal, record, &digest).await {
        Ok((file, total)) => blob_response(file, total, &headers).await,
        Err(e) => problem(e),
    }
}

pub(crate) async fn open_blob(
    frontdoor: &Frontdoor,
    principal: &Principal,
    record: &str,
    digest: &str,
) -> Result<(tokio::fs::File, u64), ab_operations::Error> {
    let current = frontdoor.service.identity.current(principal)?;
    let file = if record.starts_with("qry_") {
        match &frontdoor.service.target {
            ab_operations::CommandTarget::Remote(target) => {
                target.query_blob(&current, record, digest).await
            }
            ab_operations::CommandTarget::Local(_) => {
                frontdoor
                    .service
                    .store
                    .cached_query_blob(&current, record, digest)
                    .await
            }
        }
    } else {
        frontdoor
            .service
            .store
            .blob(&current.visibility(), record, digest)
            .await
    }?;
    let file = tokio::fs::File::from_std(file);
    let total = file
        .metadata()
        .await
        .map_err(|_| ab_operations::Code::Unavailable)?
        .len();
    Ok((file, total))
}

async fn blob_response(
    mut file: tokio::fs::File,
    total: u64,
    headers: &axum::http::HeaderMap,
) -> Response {
    let mut ranges = headers.get_all(header::RANGE).iter();
    let mut response = Response::new(Body::empty());
    let length = if let Some(range) = ranges.next() {
        let Some((start, end)) = range
            .to_str()
            .ok()
            .filter(|_| ranges.next().is_none())
            .and_then(|range| byte_range(range, total))
        else {
            let mut response = http_problem(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "invalid_range",
                "invalid range",
                false,
            );
            if let Ok(value) = format!("bytes */{total}").parse() {
                response.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            return response;
        };
        if file.seek(SeekFrom::Start(start)).await.is_err() {
            return problem(ab_operations::Code::Unavailable.into());
        }
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        if let Ok(value) = format!("bytes {start}-{end}/{total}").parse() {
            response.headers_mut().insert(header::CONTENT_RANGE, value);
        }
        end - start + 1
    } else {
        total
    };
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/octet-stream"),
    );
    response.headers_mut().insert(
        header::ACCEPT_RANGES,
        axum::http::HeaderValue::from_static("bytes"),
    );
    if let Ok(value) = length.to_string().parse() {
        response.headers_mut().insert(header::CONTENT_LENGTH, value);
    }
    let data = futures_util::stream::try_unfold(file.take(length), |mut file| async move {
        if file.limit() == 0 {
            return Ok(None);
        }
        let mut chunk = Vec::with_capacity(64 << 10);
        if file.read_buf(&mut chunk).await? == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        Ok(Some((chunk, file)))
    });
    *response.body_mut() = Body::from_stream(data);
    response
}

fn byte_range(raw: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let (start, end) = raw.strip_prefix("bytes=")?.trim().split_once('-')?;
    if !start
        .bytes()
        .chain(end.bytes())
        .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    if start.is_empty() {
        let length = end.parse::<u64>().ok()?.min(total);
        return (length > 0).then_some((total - length, total - 1));
    }
    let start = start.parse::<u64>().ok()?;
    let end = if end.is_empty() {
        total - 1
    } else {
        end.parse::<u64>().ok()?.min(total - 1)
    };
    (start <= end && start < total).then_some((start, end))
}
