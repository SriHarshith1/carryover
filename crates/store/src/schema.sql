CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    source_hash TEXT NOT NULL,
    ended TEXT NOT NULL,
    facts_pending INTEGER NOT NULL DEFAULT 1,
    private INTEGER NOT NULL DEFAULT 0,
    clean_version INTEGER NOT NULL DEFAULT 1,
    facts_last_turn TEXT
);
CREATE INDEX IF NOT EXISTS sessions_ended ON sessions(ended DESC);
CREATE VIRTUAL TABLE IF NOT EXISTS turns_fts USING fts5(session UNINDEXED, turn UNINDEXED, text);
CREATE TABLE IF NOT EXISTS requests (
    id TEXT PRIMARY KEY,
    client TEXT NOT NULL,
    status TEXT NOT NULL,
    created TEXT NOT NULL,
    json TEXT NOT NULL,
    content TEXT
);
CREATE INDEX IF NOT EXISTS requests_created ON requests(created DESC);
CREATE TABLE IF NOT EXISTS audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    ts TEXT NOT NULL,
    request TEXT,
    event TEXT NOT NULL,
    detail TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS facts (
    id TEXT PRIMARY KEY,
    session TEXT NOT NULL,
    status TEXT NOT NULL,
    created TEXT NOT NULL,
    json TEXT NOT NULL
);
