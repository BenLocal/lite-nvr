use super::*;

#[test]
fn cleanup_keeps_media_database_and_external_files() {
    let dir = std::env::temp_dir().join(format!("storage-{}", uuid::Uuid::new_v4()));
    let root = dir.join("data");
    std::fs::create_dir_all(&root).unwrap();
    assert!(open_root(&root).is_err());
    let keep = [
        "nvr.db",
        "nvr.db-wal",
        "nvr.db-shm",
        "nvr.log.prev",
        "records/camera/2026-12-14/14/01-02_1.ts",
        "www/device/camera/hls.m3u8",
        "www/device/camera/2026-12-14/14/01-02_1.ts",
        "record-merges/6762fda7-49aa-4959-b934-afed2177c5ca/recording.mp4",
        "record-merges/6762fda7-49aa-4959-b934-afed2177c5ca/partial.mp4",
    ];
    let remove = [
        "extra.mp4",
        "misc/sub/junk.txt",
        "records/camera/junk.txt",
        "record-merges/random/recording.mp4",
        "www/junk",
    ];
    for file in keep.iter().chain(&remove) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"data").unwrap();
    }
    let external = dir.join("external");
    std::fs::create_dir(&external).unwrap();
    std::fs::write(external.join("outside"), b"data").unwrap();
    std::os::unix::fs::symlink(&external, root.join("link")).unwrap();
    let fd = open_root(&root).unwrap();
    assert!(child(&fd, std::ffi::OsStr::new("link")).is_err());
    let mut report = Report::default();
    sweep(
        &fd,
        Path::new(""),
        &mut report,
        &mut media::Candidates::default(),
        Pass::Startup,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(report.removed, remove.len());
    assert_eq!(report.errors, 0);
    assert!(external.join("outside").exists());
    assert!(keep.iter().all(|f| root.join(f).exists()));
    assert!(remove.iter().all(|f| !root.join(f).exists()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hourly_cleanup_leaves_the_live_tree_to_zlm() {
    let root = std::env::temp_dir().join(format!("storage-{}", uuid::Uuid::new_v4()));
    for subdir in ["records", "record-merges", "www/device/camera"] {
        std::fs::create_dir_all(root.join(subdir)).unwrap();
    }
    let live = root.join("www/device/camera/leftover.txt");
    let archive = root.join("records/leftover.txt");
    std::fs::write(&live, "live").unwrap();
    std::fs::write(&archive, "archive").unwrap();
    let fd = open_root(&root).unwrap();
    for pass in [Pass::Hourly, Pass::Startup] {
        let mut report = Report::default();
        sweep(
            &fd,
            Path::new(""),
            &mut report,
            &mut media::Candidates::default(),
            pass,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(report.removed, 1);
        assert_eq!(report.errors, 0);
        assert_eq!(live.exists(), pass == Pass::Hourly);
        assert!(!archive.exists());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn first_hourly_pass_rechecks_recent_hls_once() {
    use std::{fs::File, time::SystemTime};

    let root = std::env::temp_dir().join(format!("storage-{}", uuid::Uuid::new_v4()));
    let relative = "camera/2026-12-14/14/01-02_1.ts";
    let archive = root.join("records").join(relative);
    let live = root.join("www/device").join(relative);
    std::fs::create_dir_all(root.join("record-merges")).unwrap();
    for path in [&archive, &live] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"segment").unwrap();
    }
    let fd = open_root(&root).unwrap();
    let db = turso::Builder::new_local(":memory:").build().await.unwrap();
    let conn = db.connect().unwrap();
    let stop = CancellationToken::new();
    let run = |pass| {
        let mut report = Report::default();
        let mut candidates =
            media::Candidates::new(&root, [(archive.clone(), "archived".into())].into());
        sweep(
            &fd,
            Path::new(""),
            &mut report,
            &mut candidates,
            pass,
            &stop,
        )
        .unwrap();
        candidates
            .reconcile(&fd, &conn, &mut report, &stop)
            .unwrap();
        assert_eq!(report.errors, 0);
        report.removed
    };
    let age = || {
        File::options()
            .write(true)
            .open(&live)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    };
    let startup = Pass::Startup;
    assert_eq!(run(startup), 0);
    assert!(live.exists());
    let other = root.join("www/device/camera/other.txt");
    std::fs::write(&other, "untouched").unwrap();
    age();
    let first = startup.next();
    assert_eq!(run(first), 1);
    assert!(!live.exists());
    assert!(other.exists());
    assert!(archive.exists());

    std::fs::write(&live, b"segment").unwrap();
    age();
    assert_eq!(run(first.next()), 0);
    assert!(live.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn orphan_merge_zero_disables_empty_directory_removal() {
    use std::time::SystemTime;

    let root = std::env::temp_dir().join(format!("storage-{}", uuid::Uuid::new_v4()));
    let orphan_id = uuid::Uuid::new_v4().to_string();
    let orphan_dir = root.join("record-merges").join(&orphan_id);
    for subdir in ["records", "www"] {
        std::fs::create_dir_all(root.join(subdir)).unwrap();
    }
    std::fs::create_dir_all(&orphan_dir).unwrap();
    let old = SystemTime::now() - Duration::from_secs(2 * 3600);
    std::fs::File::open(&orphan_dir)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let fd = open_root(&root).unwrap();
    let db = turso::Builder::new_local(":memory:").build().await.unwrap();
    let conn = db.connect().unwrap();
    conn.execute_batch(include_str!(
        "../../../nvr-db/migrations/20261214_record_merge_tasks.sql"
    ))
    .await
    .unwrap();

    let stop = CancellationToken::new();
    let (r0, r1) = tokio::task::spawn_blocking(move || {
        let mut policy = crate::cleanup::CleanupConfig {
            orphan_merge_hours: 0,
            remove_empty_dirs: true,
            ..Default::default()
        };
        let mut r0 = Report::default();
        maintenance::clean_merges(&fd, &conn, &policy, &mut r0, &stop).unwrap();
        assert!(orphan_dir.exists());

        policy.orphan_merge_hours = 1;
        let mut r1 = Report::default();
        maintenance::clean_merges(&fd, &conn, &policy, &mut r1, &stop).unwrap();
        assert!(!orphan_dir.exists());
        (r0, r1)
    })
    .await
    .unwrap();
    assert_eq!(r0.directories, 0);
    assert_eq!(r1.directories, 1);

    std::fs::remove_dir_all(root).unwrap();
}
