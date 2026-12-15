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
