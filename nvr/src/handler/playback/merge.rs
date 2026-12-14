use super::*;
use crate::{handler::ok_empty, record_merge};
use nvr_db::record_merge_task::Task;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

pub(super) fn router() -> Router {
    Router::new()
        .route("/merge/tasks", get(list).post(create))
        .route("/merge/tasks/{id}", get(detail).delete(delete))
        .route("/merge/tasks/{id}/delete", post(delete))
        .route("/merge/tasks/{id}/cancel", post(cancel))
        .route("/merge/tasks/{id}/retry", post(retry))
        .route("/merge/tasks/{id}/rename", post(rename))
        .route("/merge/tasks/{id}/download", get(download))
}

#[derive(Deserialize)]
struct Create {
    device_id: String,
    segment_ids: Option<Vec<String>>,
    start_time: Option<i64>,
    end_time: Option<i64>,
    file_name: String,
}
async fn create(Json(body): Json<Create>) -> ApiJsonResult<Task> {
    use record_merge::Selection;
    let selection = match (body.segment_ids, body.start_time, body.end_time) {
        (Some(ids), None, None) => Selection::Segments(ids),
        (None, Some(start), Some(end)) => Selection::Range { start, end },
        _ => return Err(anyhow::anyhow!("请选择录像片段或指定完整时间范围").into()),
    };
    Ok(ok_json(
        record_merge::create(body.device_id, selection, body.file_name).await?,
    ))
}
async fn list() -> ApiJsonResult<Vec<Task>> {
    Ok(ok_json(record_merge::list().await?))
}
async fn detail(Path(id): Path<String>) -> ApiJsonResult<Task> {
    Ok(ok_json(record_merge::get(&id).await?))
}
#[derive(Deserialize)]
struct Rename {
    file_name: String,
}

async fn rename(Path(id): Path<String>, Json(body): Json<Rename>) -> ApiJsonResult<Task> {
    Ok(ok_json(record_merge::rename(&id, body.file_name).await?))
}

async fn retry(Path(id): Path<String>) -> ApiJsonResult<Task> {
    Ok(ok_json(record_merge::retry(&id).await?))
}
async fn cancel(Path(id): Path<String>) -> ApiJsonResult<()> {
    record_merge::cancel(&id).await?;
    Ok(ok_empty())
}
async fn delete(Path(id): Path<String>) -> ApiJsonResult<()> {
    record_merge::delete(&id).await?;
    Ok(ok_empty())
}

async fn download(Path(id): Path<String>, headers: HeaderMap) -> ApiResult<Response> {
    let (mut file, name) = record_merge::download(&id).await?;
    let len = file.metadata().await?.len() as usize;
    let mut response = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, no-store");
    let mut count = len as u64;
    if let Some(range) = headers.get(header::RANGE) {
        let Ok((start, end)) = parse_range_header(range.to_str().unwrap_or_default(), len) else {
            return Ok(response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .body(Body::empty())?);
        };
        file.seek(std::io::SeekFrom::Start(start as u64)).await?;
        count = (end - start + 1) as u64;
        response = response
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    let encoded: String = name.bytes().map(|b| format!("%{b:02X}")).collect();
    Ok(response
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CONTENT_LENGTH, count)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"recording.mp4\"; filename*=UTF-8''{encoded}"),
        )
        .body(Body::from_stream(ReaderStream::new(file.take(count))))?)
}
