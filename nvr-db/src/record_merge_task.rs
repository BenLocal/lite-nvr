use serde::{Deserialize, Serialize};
use turso::Connection;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Waiting,
    Running,
    Completed,
    Failed,
    Cancelled,
    Expired,
}

impl Status {
    pub fn active(self) -> bool {
        matches!(self, Self::Pending | Self::Waiting | Self::Running)
    }
}

#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub device_id: String,
    pub device_name: String,
    #[serde(default)]
    pub time_range: Option<TimeRange>,
    pub segment_ids: Vec<String>,
    pub file_name: String,
    pub file_size: u64,
    pub duration: f64,
    pub progress: u8,
    pub status: Status,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub download_url: Option<String>,
}

pub async fn save(conn: &Connection, task: &Task) -> anyhow::Result<()> {
    let snapshot = serde_json::to_string(task)?;
    let status = serde_json::to_value(task.status)?;
    conn.execute(
        "INSERT INTO record_merge_tasks(id,status,expires_at,snapshot) VALUES (?1,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET status=excluded.status,
         expires_at=excluded.expires_at,snapshot=excluded.snapshot",
        (
            task.id.as_str(),
            status.as_str().unwrap(),
            task.expires_at,
            snapshot,
        ),
    )
    .await?;
    Ok(())
}

async fn query(
    conn: &Connection,
    suffix: &str,
    param: impl turso::IntoParams,
) -> anyhow::Result<Vec<Task>> {
    let mut rows = conn
        .query(
            &format!("SELECT snapshot FROM record_merge_tasks {suffix}"),
            param,
        )
        .await?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next().await? {
        tasks.push(serde_json::from_str(&row.get::<String>(0)?)?);
    }
    Ok(tasks)
}

pub async fn get(conn: &Connection, id: &str) -> anyhow::Result<Task> {
    query(conn, "WHERE id=?1", [id])
        .await?
        .pop()
        .ok_or_else(|| anyhow::anyhow!("合并任务不存在"))
}

pub async fn list(conn: &Connection) -> anyhow::Result<Vec<Task>> {
    query(conn, "ORDER BY rowid DESC", ()).await
}

pub async fn active(conn: &Connection) -> anyhow::Result<Vec<Task>> {
    query(
        conn,
        "WHERE status IN ('pending','waiting','running') ORDER BY rowid",
        (),
    )
    .await
}

/// Skip future jobs and unsealed ranges without loading every waiting task.
pub async fn next(conn: &Connection, now: i64, cutoff: i64) -> anyhow::Result<Option<Task>> {
    Ok(query(
        conn,
        "WHERE status IN ('pending','waiting','running')
         AND coalesce(json_extract(snapshot, '$.time_range.end'), 0) <= ?1
         AND (status != 'waiting' OR json_extract(snapshot, '$.time_range.end') <= ?2
              OR EXISTS (SELECT 1 FROM record_segments
                         WHERE stream = json_extract(snapshot, '$.device_id')
                           AND start_time < json_extract(snapshot, '$.time_range.end')
                           AND start_time + duration >= json_extract(snapshot, '$.time_range.end')))
         ORDER BY rowid LIMIT 1",
        (now, cutoff),
    )
    .await?
    .pop())
}

/// A corrupt snapshot must not prevent expiry of other completed tasks.
pub async fn due(conn: &Connection, now: i64) -> anyhow::Result<Vec<anyhow::Result<Task>>> {
    let mut rows = conn.query(
        "SELECT id,snapshot FROM record_merge_tasks WHERE status='completed' AND expires_at<=?1 ORDER BY expires_at", [now]
    ).await?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next().await? {
        let id = row.get::<String>(0)?;
        let decoded = (|| {
            let task: Task = serde_json::from_str(&row.get::<String>(1)?)?;
            anyhow::ensure!(
                task.id == id
                    && task.status == Status::Completed
                    && task.expires_at.is_some_and(|end| end <= now),
                "inconsistent expiry state"
            );
            Ok(task)
        })();
        tasks.push(decoded.map_err(|e: anyhow::Error| e.context(format!("merge task {id}"))));
    }
    Ok(tasks)
}

/// Directory cleanup only needs lifecycle state, not potentially large source lists.
pub async fn statuses(
    conn: &Connection,
) -> anyhow::Result<std::collections::HashMap<String, Status>> {
    let mut rows = conn
        .query("SELECT id,status FROM record_merge_tasks", ())
        .await?;
    let mut result = std::collections::HashMap::new();
    while let Some(row) = rows.next().await? {
        let status = serde_json::from_value(serde_json::Value::String(row.get::<String>(1)?))?;
        result.insert(row.get::<String>(0)?, status);
    }
    Ok(result)
}

pub async fn delete(conn: &Connection, id: &str) -> anyhow::Result<()> {
    conn.execute("DELETE FROM record_merge_tasks WHERE id=?1", [id])
        .await?;
    Ok(())
}
