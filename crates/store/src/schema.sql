CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    source_hash TEXT NOT NULL,
    ended TEXT NOT NULL,
    facts_pending INTEGER NOT NULL DEFAULT 1,
    private INTEGER NOT NULL DEFAULT 0,
    clean_version INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS sessions_ended ON sessions(ended DESC);
CREATE VIRTUAL TABLE IF NOT EXISTS turns_fts USING fts5(session UNINDEXED, turn UNINDEXED, text);
