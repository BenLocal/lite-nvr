use super::*;

#[tokio::test]
async fn failed_file_removal_preserves_database_record() {
    let db = turso::Builder::new_local(":memory:").build().await.unwrap();
    let conn = db.connect().unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20261214_record_merge_tasks.sql"
    ))
    .await
    .unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20260317_record_segment.sql"
    ))
    .await
    .unwrap();
    let dir = std::env::temp_dir().join(format!("nvr-cleanup-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&dir).await.unwrap();
    let path = dir.to_string_lossy().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO record_segments (id,file_path,create_time,update_time) VALUES (?1,?2,?3,?3)",
        ("failed", path.as_str(), now.as_str()),
    )
    .await
    .unwrap();
    let segment = record_segment::get("failed", &conn).await.unwrap().unwrap();
    let result = remove_checked(&[segment], &conn, None, Some(&dir))
        .await
        .unwrap();
    assert_eq!(result.removed, 0);
    assert_eq!(result.freed, 0);
    assert_eq!(result.failed, 1);
    let kept = record_segment::get("failed", &conn)
        .await
        .unwrap()
        .is_some();
    tokio::fs::remove_dir(&dir).await.unwrap();
    assert!(
        kept,
        "file deletion failed but the DB row was still removed"
    );
}

#[tokio::test]
async fn size_cleanup_skips_failed_files_and_counts_only_successes() {
    let db = turso::Builder::new_local(":memory:").build().await.unwrap();
    let conn = db.connect().unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20261214_record_merge_tasks.sql"
    ))
    .await
    .unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20260317_record_segment.sql"
    ))
    .await
    .unwrap();
    let dir = std::env::temp_dir().join(format!("nvr-cleanup-batch-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&dir).await.unwrap();
    let first = dir.join("first.ts");
    let second = dir.join("second.ts");
    tokio::fs::write(&first, vec![0u8; 10]).await.unwrap();
    tokio::fs::write(&second, vec![0u8; 20]).await.unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    for (id, path, size) in [
        ("failed", dir.clone(), 100),
        ("first", first.clone(), 10),
        ("second", second.clone(), 20),
    ] {
        conn.execute("INSERT INTO record_segments (id,file_path,file_size,create_time,update_time) VALUES (?1,?2,?3,?4,?4)", (id,path.to_string_lossy().as_ref(),size,now.as_str())).await.unwrap();
    }
    let ids = vec!["failed".into(), "first".into(), "second".into()];
    let mut records = record_segment::list_by_ids(&ids, &conn).await.unwrap();
    records.sort_by_key(|r| ids.iter().position(|id| id == &r.id).unwrap());
    let result = remove_checked(&records, &conn, Some(15), Some(&dir))
        .await
        .unwrap();
    assert_eq!((result.removed, result.freed, result.failed), (2, 30, 1));
    assert!(
        record_segment::get("failed", &conn)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(record_segment::count(&conn).await.unwrap(), 1);
    assert!(!first.exists() && !second.exists());
    tokio::fs::remove_dir(&dir).await.unwrap();
}

#[tokio::test]
async fn only_manual_deletion_immediately_removes_a_missing_row() {
    let db = turso::Builder::new_local(":memory:").build().await.unwrap();
    let conn = db.connect().unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20261214_record_merge_tasks.sql"
    ))
    .await
    .unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20260317_record_segment.sql"
    ))
    .await
    .unwrap();
    let path = std::env::temp_dir().join(format!("missing-nvr-file-{}", uuid::Uuid::new_v4()));
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute("INSERT INTO record_segments (id,file_path,create_time,update_time) VALUES ('missing',?1,?2,?2)",(path.to_string_lossy().as_ref(),now.as_str())).await.unwrap();
    let records = record_segment::list(&conn).await.unwrap();
    let result = remove_checked(&records, &conn, None, path.parent())
        .await
        .unwrap();
    assert_eq!((result.removed, result.freed, result.failed), (0, 0, 0));
    assert_eq!(record_segment::count(&conn).await.unwrap(), 1);
    let result = remove_checked(&records, &conn, None, None).await.unwrap();
    assert_eq!((result.removed, result.failed), (1, 0));
    assert_eq!(record_segment::count(&conn).await.unwrap(), 0);
}

#[tokio::test]
async fn retention_skips_merge_sources_until_all_tasks_finish() {
    use nvr_db::record_merge_task::{self as tasks, Status, Task};
    let db = turso::Builder::new_local(":memory:").build().await.unwrap();
    let conn = db.connect().unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20261214_record_merge_tasks.sql"
    ))
    .await
    .unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20260317_record_segment.sql"
    ))
    .await
    .unwrap();
    let dir = std::env::temp_dir().join(format!("nvr-merge-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&dir).await.unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    for id in ["protected", "other"] {
        let path = dir.join(id);
        tokio::fs::write(&path, b"test").await.unwrap();
        conn.execute(
            "INSERT INTO record_segments(id,file_path,create_time,update_time) VALUES(?1,?2,?3,?3)",
            (id, path.to_str().unwrap(), now.as_str()),
        )
        .await
        .unwrap();
    }
    let mut task = Task {
        id: "one".into(),
        device_id: "test".into(),
        device_name: "test".into(),
        time_range: None,
        segment_ids: vec!["protected".into(), "another".into()],
        file_name: "test.mp4".into(),
        status: Status::Pending,
        progress: 0,
        file_size: 0,
        duration: 0.,
        created_at: 0,
        started_at: None,
        finished_at: None,
        expires_at: None,
        error_message: None,
        download_url: None,
    };
    tasks::save(&conn, &task).await.unwrap();
    task.id = "two".into();
    task.status = Status::Running;
    tasks::save(&conn, &task).await.unwrap();
    let records = record_segment::list(&conn).await.unwrap();
    assert!(remove_checked(&records, &conn, None, None).await.is_err());
    assert!(dir.join("other").exists());
    assert_eq!(
        remove_checked(&records, &conn, None, Some(&dir))
            .await
            .unwrap()
            .removed,
        1
    );
    assert!(!dir.join("other").exists());
    let remaining = record_segment::list(&conn).await.unwrap();
    task.status = Status::Completed;
    tasks::save(&conn, &task).await.unwrap();
    assert_eq!(
        remove_checked(&remaining, &conn, None, Some(&dir))
            .await
            .unwrap()
            .removed,
        0
    );
    assert!(dir.join("protected").exists());
    task.id = "one".into();
    task.status = Status::Cancelled;
    tasks::save(&conn, &task).await.unwrap();
    assert_eq!(
        remove_checked(&remaining, &conn, None, Some(&dir))
            .await
            .unwrap()
            .removed,
        1
    );
    tokio::fs::remove_dir(dir).await.unwrap();
}

#[test]
fn old_settings_gain_reserve_and_grace_defaults() {
    let cfg: CleanupConfig =
        serde_json::from_str(r#"{"enabled":true,"max_age_days":7,"max_total_gb":40}"#).unwrap();
    assert_eq!(
        (
            cfg.min_free_gb,
            cfg.missing_index_hours,
            cfg.orphan_merge_hours
        ),
        (10, 24, 24)
    );
    assert!(cfg.remove_empty_dirs);
    assert_eq!(space_deficit(10, 6, 100).unwrap(), 4);
    assert_eq!(space_deficit(0, 0, 100).unwrap(), 0);
    assert_eq!(space_deficit(10, 11, 100).unwrap(), 0);
    assert!(space_deficit(10, 1, 10).is_err());
}

#[tokio::test]
async fn pressure_only_deletes_enough_eligible_archives() {
    let db = turso::Builder::new_local(":memory:").build().await.unwrap();
    let conn = db.connect().unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20261214_record_merge_tasks.sql"
    ))
    .await
    .unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20260317_record_segment.sql"
    ))
    .await
    .unwrap();
    let dir = std::env::temp_dir().join(format!("nvr-space-{}", uuid::Uuid::new_v4()));
    let root = dir.join("records");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(dir.join("outside.ts"), [0; 10]).unwrap();
    std::os::unix::fs::symlink(&dir, root.join("link")).unwrap();
    let stamp = chrono::Utc::now().to_rfc3339();
    for (index, id) in ["missing.ts", "link/outside.ts", "old.ts", "new.ts"]
        .iter()
        .enumerate()
    {
        let path = root.join(id);
        if index >= 2 {
            std::fs::write(&path, [0; 10]).unwrap();
        }
        conn.execute("INSERT INTO record_segments (id,file_path,start_time,file_size,create_time,update_time) VALUES (?1,?2,?3,100,?4,?4)",(*id,path.to_string_lossy().as_ref(),index as i64,stamp.as_str())).await.unwrap();
    }
    let mut records = record_segment::list(&conn).await.unwrap();
    records.reverse();
    let result = prune_for_space(records, &root, &conn, 15, 8).await.unwrap();
    assert_eq!((result.removed, result.freed), (1, 10));
    assert!(!root.join("old.ts").exists());
    assert!(root.join("new.ts").exists());
    assert!(dir.join("outside.ts").exists());
    assert_eq!(record_segment::count(&conn).await.unwrap(), 3);
    std::fs::remove_dir_all(dir).unwrap();
}
