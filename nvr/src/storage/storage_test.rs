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
    sweep(&fd, Path::new(""), &mut report, &CancellationToken::new()).unwrap();
    assert_eq!(report.removed, remove.len());
    assert_eq!(report.errors, 0);
    assert!(external.join("outside").exists());
    assert!(keep.iter().all(|f| root.join(f).exists()));
    assert!(remove.iter().all(|f| !root.join(f).exists()));
    std::fs::remove_dir_all(dir).unwrap();
}
