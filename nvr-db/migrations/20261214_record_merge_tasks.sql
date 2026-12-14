CREATE TABLE IF NOT EXISTS record_merge_tasks (
    id TEXT PRIMARY KEY,
    status TEXT NOT NULL,
    expires_at INTEGER,
    snapshot TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_merge_queue ON record_merge_tasks(status, expires_at);
