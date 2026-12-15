use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::{
    db::app_db_conn,
    handler::{ApiJsonResult, ApiResult, ok_json},
};

async fn segment_file_exists(path: &str) -> bool {
    tokio::fs::metadata(path).await.is_ok()
}

async fn filter_existing_records(
    records: Vec<nvr_db::record_segment::RecordSegment>,
) -> Vec<nvr_db::record_segment::RecordSegment> {
    let mut existing = Vec::with_capacity(records.len());
    for record in records {
        if segment_file_exists(&record.file_path).await {
            existing.push(record);
        } else {
            log::warn!(
                "Playback segment file missing, skip record id={}, path={}",
                record.id,
                record.file_path
            );
        }
    }
    existing
}

mod merge;
pub fn playback_router() -> Router {
    Router::new()
        .merge(merge::router())
        .route("/list", get(list_playback))
        .route("/device/list", get(list_playback))
        .route("/device/{device_id}/segments", get(list_device_segments))
        .route(
            "/device/{device_id}/segments/delete",
            post(delete_device_segments),
        )
        .route("/device/{device_id}/today", get(list_today_device_segments))
        .route("/playlist/{device_id}", get(playback_playlist))
        .route("/segment-playlist/{id}", get(segment_playlist))
        .route("/segments/delete", post(delete_segments))
        .route("/segment/{id}", get(play_segment))
        .route("/segment/{id}/delete", post(delete_segment))
}

#[derive(Debug, Serialize)]
struct PlaybackSegmentItem {
    id: String,
    start_time: u64,
    duration: f32,
    file_size: usize,
    file_name: String,
    file_path: String,
    video_codec: String,
    video_width: i32,
    video_height: i32,
    video_fps: f32,
    video_bit_rate: i64,
    audio_codec: String,
    audio_sample_rate: i32,
    audio_channels: i32,
    audio_bit_rate: i64,
    create_time: String,
    update_time: String,
}

#[derive(Debug, Serialize)]
struct DevicePlaybackItem {
    device_id: String,
    device_name: String,
    input_type: String,
    segment_count: usize,
}

#[derive(Debug, Deserialize)]
struct PlaybackListQuery {
    page: Option<usize>,
    page_size: Option<usize>,
}

#[derive(Debug, Serialize)]
struct PlaybackListResponse {
    items: Vec<DevicePlaybackItem>,
    page: usize,
    page_size: usize,
    total: usize,
}

#[derive(Debug, Deserialize)]
struct PlaybackSegmentsQuery {
    page: Option<usize>,
    page_size: Option<usize>,
}

async fn list_playback(
    Query(query): Query<PlaybackListQuery>,
) -> ApiJsonResult<PlaybackListResponse> {
    let conn = app_db_conn()?;
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 100);
    let total = nvr_db::device::count(&conn).await?;
    let devices = nvr_db::device::list_page(page, page_size, &conn).await?;
    let streams = devices
        .iter()
        .map(|device| device.id.clone())
        .collect::<Vec<_>>();
    let segment_counts = nvr_db::record_segment::count_by_streams(&streams, &conn).await?;

    let items = devices
        .into_iter()
        .map(|device| {
            let device_id = device.id.clone();
            DevicePlaybackItem {
                device_id,
                device_name: device.name,
                input_type: device.input_type,
                segment_count: segment_counts.get(&device.id).copied().unwrap_or(0),
            }
        })
        .collect::<Vec<_>>();

    Ok(ok_json(PlaybackListResponse {
        items,
        page,
        page_size,
        total,
    }))
}

#[derive(Debug, Serialize)]
struct PlaybackSegmentsResponse {
    items: Vec<PlaybackSegmentItem>,
    page: usize,
    page_size: usize,
    total: usize,
}

async fn list_device_segments(
    Path(device_id): Path<String>,
    Query(query): Query<PlaybackSegmentsQuery>,
) -> ApiJsonResult<PlaybackSegmentsResponse> {
    let conn = app_db_conn()?;
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(8).clamp(1, 100);
    let total = nvr_db::record_segment::count_by_stream(&device_id, &conn).await?;
    let records = filter_existing_records(
        nvr_db::record_segment::list_by_stream_page(&device_id, page, page_size, &conn).await?,
    )
    .await;
    Ok(ok_json(PlaybackSegmentsResponse {
        items: records
            .into_iter()
            .map(playback_segment_item_from_record)
            .collect(),
        page,
        page_size,
        total,
    }))
}

async fn list_today_device_segments(
    Path(device_id): Path<String>,
) -> ApiJsonResult<Vec<PlaybackSegmentItem>> {
    let conn = app_db_conn()?;
    let now = chrono::Local::now();
    let day_start = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| anyhow::anyhow!("invalid local day start"))?
        .and_local_timezone(chrono::Local)
        .single()
        .ok_or_else(|| anyhow::anyhow!("invalid local timezone conversion"))?
        .timestamp() as u64;
    let day_end = day_start + 24 * 60 * 60;
    let records = filter_existing_records(
        nvr_db::record_segment::list_by_stream_time_range(&device_id, day_start, day_end, &conn)
            .await?,
    )
    .await;
    Ok(ok_json(
        records
            .into_iter()
            .map(playback_segment_item_from_record)
            .collect(),
    ))
}

async fn play_segment(headers: HeaderMap, Path(id): Path<String>) -> ApiResult<Response> {
    let conn = app_db_conn()?;
    let segment = nvr_db::record_segment::get(&id, &conn)
        .await?
        .ok_or_else(|| anyhow::anyhow!("record segment not found"))?;
    let content_len = match tokio::fs::metadata(&segment.file_path).await {
        Ok(meta) => meta.len() as usize,
        Err(_) => {
            return Err(
                anyhow::anyhow!("record segment file not found: {}", segment.file_path).into(),
            );
        }
    };
    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);

    let (status, body, content_range, response_len) = if let Some(range_header) = range.as_deref() {
        let (start, end) = match parse_range_header(range_header, content_len) {
            Ok(range) => range,
            Err(()) => {
                let mut response = Response::new(Body::empty());
                *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                response
                    .headers_mut()
                    .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                response.headers_mut().insert(
                    header::CONTENT_RANGE,
                    HeaderValue::from_str(&format!("bytes */{}", content_len))?,
                );
                return Ok(response);
            }
        };
        // Read only the requested range via seek instead of the whole file:
        // hls.js issues many byte-range requests per segment, and re-reading the
        // entire TS file for each was the main cause of slow playback startup.
        let len = end - start + 1;
        let chunk = read_file_range(&segment.file_path, start as u64, len).await?;
        (
            StatusCode::PARTIAL_CONTENT,
            chunk,
            Some(format!("bytes {}-{}/{}", start, end, content_len)),
            len,
        )
    } else {
        let content = tokio::fs::read(&segment.file_path).await?;
        let len = content.len();
        (StatusCode::OK, content, None, len)
    };

    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp2t"));
    response
        .headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("inline; filename=\"{}\"", segment.file_name))?,
    );
    response.headers_mut().insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&response_len.to_string())?,
    );
    if let Some(content_range) = content_range {
        response.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&content_range)?,
        );
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    Ok(response)
}

#[derive(Debug, Serialize)]
struct DeleteSegmentsResult {
    deleted: usize,
}

#[derive(Debug, Deserialize)]
struct DeleteSegmentsRequest {
    ids: Vec<String>,
}

async fn delete_segment(Path(id): Path<String>) -> ApiJsonResult<DeleteSegmentsResult> {
    let conn = app_db_conn()?;
    let records = nvr_db::record_segment::get(&id, &conn)
        .await?
        .into_iter()
        .collect::<Vec<_>>();
    let deleted = delete_record_files(&records, &conn).await?;
    Ok(ok_json(DeleteSegmentsResult { deleted }))
}

async fn delete_segments(
    Json(req): Json<DeleteSegmentsRequest>,
) -> ApiJsonResult<DeleteSegmentsResult> {
    let conn = app_db_conn()?;
    let records = nvr_db::record_segment::list_by_ids(&req.ids, &conn).await?;
    let deleted = delete_record_files(&records, &conn).await?;
    Ok(ok_json(DeleteSegmentsResult { deleted }))
}

async fn delete_device_segments(
    Path(device_id): Path<String>,
) -> ApiJsonResult<DeleteSegmentsResult> {
    let conn = app_db_conn()?;
    let records = nvr_db::record_segment::list_by_stream(&device_id, &conn).await?;
    let deleted = delete_record_files(&records, &conn).await?;
    Ok(ok_json(DeleteSegmentsResult { deleted }))
}

async fn delete_record_files(
    records: &[nvr_db::record_segment::RecordSegment],
    conn: &turso::Connection,
) -> anyhow::Result<usize> {
    let result = crate::cleanup::remove_checked(records, conn, None, None).await?;
    if result.failed > 0 {
        anyhow::bail!(
            "Failed to delete {} recording file(s); {} deleted",
            result.failed,
            result.removed
        );
    }
    Ok(result.removed)
}

/// Read `len` bytes starting at `start` from `path` without loading the rest of
/// the file into memory.
async fn read_file_range(path: &str, start: u64, len: usize) -> anyhow::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).await?;
    Ok(buf)
}

fn parse_range_header(range: &str, content_len: usize) -> Result<(usize, usize), ()> {
    if content_len == 0 {
        return Err(());
    }
    let bytes = range.strip_prefix("bytes=").ok_or(())?;
    let (start, end) = bytes.split_once('-').ok_or(())?;

    let (start, end) = match (start.trim(), end.trim()) {
        ("", "") => return Err(()),
        ("", suffix) => {
            let suffix_len = suffix.parse::<usize>().map_err(|_| ())?;
            if suffix_len == 0 {
                return Err(());
            }
            let start = content_len.saturating_sub(suffix_len);
            (start, content_len - 1)
        }
        (start, "") => {
            let start = start.parse::<usize>().map_err(|_| ())?;
            if start >= content_len {
                return Err(());
            }
            (start, content_len - 1)
        }
        (start, end) => {
            let start = start.parse::<usize>().map_err(|_| ())?;
            let end = end.parse::<usize>().map_err(|_| ())?;
            if start > end || start >= content_len {
                return Err(());
            }
            (start, end.min(content_len - 1))
        }
    };

    Ok((start, end))
}

/// Optional `?token=` on playlist requests. Header-less players (Safari
/// native HLS, and hls.js segment fetches) authenticate via this query param,
/// so the m3u8 bodies we emit must carry it through to the segment URIs.
/// Only echo when the query token matches the authenticated `AuthUser` token
/// and contains no whitespace or control characters (preventing injection when
/// a request authenticates via `Authorization: Bearer` while passing a bogus
/// `?token=`).
#[derive(Deserialize)]
struct PlaylistTokenQuery {
    token: Option<String>,
}

impl PlaylistTokenQuery {
    /// `?token=...` suffix for generated segment URIs, or empty.
    fn uri_suffix(&self, auth: Option<&crate::auth::AuthUser>) -> String {
        let Some(auth) = auth else {
            return String::new();
        };
        let Some(query_token) = self.token.as_deref() else {
            return String::new();
        };
        if auth.token.is_empty()
            || query_token != auth.token
            || auth
                .token
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return String::new();
        }
        format!("?token={}", auth.token)
    }
}

async fn segment_playlist(
    Path(id): Path<String>,
    Query(query): Query<PlaylistTokenQuery>,
    auth: Option<axum::Extension<crate::auth::AuthUser>>,
) -> ApiResult<Response> {
    let conn = app_db_conn()?;
    let segment = nvr_db::record_segment::get(&id, &conn)
        .await?
        .ok_or_else(|| anyhow::anyhow!("record segment not found"))?;
    if !segment_file_exists(&segment.file_path).await {
        return Err(anyhow::anyhow!("record segment file not found: {}", segment.file_path).into());
    }

    // A single-entry VOD playlist: one #EXTINF spanning the whole .ts file, no
    // byte-range splitting. hls.js reads the real duration straight from EXTINF
    // (so the seekbar is a proper VOD bar immediately, not a live one) and
    // decodes one contiguous segment — there are no mid-GOP byte-range
    // boundaries for it to stutter on. Byte-level seeking is still available
    // because /api/playback/segment/{id} honors Range requests.
    let target_duration = (segment.duration.ceil() as i32).max(1);
    let token_suffix = query.uri_suffix(auth.as_ref().map(|axum::Extension(u)| u));
    let lines = [
        "#EXTM3U".to_string(),
        "#EXT-X-VERSION:3".to_string(),
        format!("#EXT-X-TARGETDURATION:{}", target_duration),
        "#EXT-X-MEDIA-SEQUENCE:0".to_string(),
        "#EXT-X-PLAYLIST-TYPE:VOD".to_string(),
        format!("#EXTINF:{:.3},", segment.duration),
        format!("/api/playback/segment/{}{}", segment.id, token_suffix),
        "#EXT-X-ENDLIST".to_string(),
    ];
    let body = lines.join("\n");

    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.apple.mpegurl"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn playback_playlist(
    Path(device_id): Path<String>,
    Query(query): Query<PlaylistTokenQuery>,
    auth: Option<axum::Extension<crate::auth::AuthUser>>,
) -> ApiResult<Response> {
    let conn = app_db_conn()?;
    let device = nvr_db::device::get(&device_id, &conn)
        .await?
        .ok_or_else(|| anyhow::anyhow!("device not found"))?;
    let all_records = nvr_db::record_segment::list(&conn).await?;
    let now = chrono::Local::now();
    let day_start = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| anyhow::anyhow!("invalid local day start"))?
        .and_local_timezone(chrono::Local)
        .single()
        .ok_or_else(|| anyhow::anyhow!("invalid local timezone conversion"))?
        .timestamp_millis();
    let day_end = day_start + 24 * 60 * 60 * 1000;

    let mut segments = all_records
        .into_iter()
        .filter(|record| {
            if record.stream != device.id {
                return false;
            }
            let start_ms = (record.start_time as i64) * 1000;
            let end_ms = start_ms + (record.duration * 1000.0) as i64;
            end_ms > day_start && start_ms < day_end
        })
        .collect::<Vec<_>>();
    segments = filter_existing_records(segments).await;
    segments.sort_by_key(|record| record.start_time);

    let target_duration = segments
        .iter()
        .map(|record| record.duration.ceil() as i32)
        .max()
        .unwrap_or(60)
        .max(1);

    let mut lines = vec![
        "#EXTM3U".to_string(),
        "#EXT-X-VERSION:3".to_string(),
        format!("#EXT-X-TARGETDURATION:{}", target_duration),
        "#EXT-X-MEDIA-SEQUENCE:0".to_string(),
        "#EXT-X-PLAYLIST-TYPE:VOD".to_string(),
    ];

    for (index, record) in segments.iter().enumerate() {
        // Each recorded .ts is an independent capture (a new ZLM publish resets
        // the PTS to ~0), so consecutive segments have overlapping timestamps.
        // Without an explicit discontinuity hls.js tries to stitch them into one
        // monotonic timeline, fails to append the second segment, and the whole
        // day playlist stops playing. Marking every boundary discontinuous makes
        // the player re-baseline each segment's PTS and lay them out by EXTINF.
        if index > 0 {
            lines.push("#EXT-X-DISCONTINUITY".to_string());
        }
        lines.push(format!("#EXTINF:{:.3},", record.duration));
        lines.push(format!(
            "#EXT-X-PROGRAM-DATE-TIME:{}",
            chrono::DateTime::from_timestamp(record.start_time as i64, 0)
                .map(|dt| dt.to_rfc3339())
                .unwrap_or_default()
        ));
        lines.push(format!(
            "/api/playback/segment/{}{}",
            record.id,
            query.uri_suffix(auth.as_ref().map(|axum::Extension(u)| u))
        ));
    }
    lines.push("#EXT-X-ENDLIST".to_string());

    let mut response = Response::new(Body::from(lines.join("\n")));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.apple.mpegurl"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

fn playback_segment_item_from_record(
    record: nvr_db::record_segment::RecordSegment,
) -> PlaybackSegmentItem {
    PlaybackSegmentItem {
        id: record.id,
        start_time: record.start_time,
        duration: record.duration,
        file_size: record.file_size,
        file_name: record.file_name,
        file_path: record.file_path,
        video_codec: record.video_codec,
        video_width: record.video_width,
        video_height: record.video_height,
        video_fps: record.video_fps,
        video_bit_rate: record.video_bit_rate,
        audio_codec: record.audio_codec,
        audio_sample_rate: record.audio_sample_rate,
        audio_channels: record.audio_channels,
        audio_bit_rate: record.audio_bit_rate,
        create_time: record.create_time.to_rfc3339(),
        update_time: record.update_time.to_rfc3339(),
    }
}

#[cfg(test)]
#[path = "playback_test.rs"]
mod playback_test;
