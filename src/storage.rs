//! SQLite store: one private per-user database (issue #5). Minimal M1.1 schema only.
use crate::git::RepoLocation;
use crate::{identity, Error, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

const MIGRATIONS: &[(i64, &str)] = &[(
    1,
    "
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        common_dir BLOB NOT NULL UNIQUE,
        created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
    );
    CREATE TABLE worktrees (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        toplevel BLOB NOT NULL UNIQUE,
        authorization_generation INTEGER NOT NULL DEFAULT 1,
        collect_history INTEGER NOT NULL DEFAULT 1,
        paused INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE source_streams (
        id TEXT PRIMARY KEY,
        provider TEXT NOT NULL,
        locator BLOB NOT NULL,
        generation TEXT NOT NULL,
        UNIQUE (provider, locator, generation)
    );
    CREATE TABLE source_records (
        key TEXT PRIMARY KEY,
        stream_id TEXT NOT NULL REFERENCES source_streams(id) ON DELETE CASCADE,
        ordinal INTEGER NOT NULL,
        byte_offset INTEGER,
        worktree_id TEXT REFERENCES worktrees(id) ON DELETE CASCADE,
        UNIQUE (stream_id, ordinal)
    );
    CREATE TABLE artifacts (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        availability TEXT NOT NULL,
        representation TEXT NOT NULL,
        byte_length INTEGER,
        content_digest TEXT,
        content BLOB,
        worktree_id TEXT REFERENCES worktrees(id) ON DELETE CASCADE
    );
    CREATE TABLE events (
        key TEXT PRIMARY KEY,
        record_key TEXT NOT NULL REFERENCES source_records(key) ON DELETE CASCADE,
        extraction_key TEXT,
        revision INTEGER NOT NULL,
        kind TEXT NOT NULL,
        occurred_at TEXT,
        observed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
        payload TEXT NOT NULL CHECK (json_valid(payload))
    );
    CREATE INDEX events_record ON events(record_key);
    CREATE TABLE source_checkpoints (
        stream_id TEXT PRIMARY KEY REFERENCES source_streams(id) ON DELETE CASCADE,
        committed_ordinal INTEGER NOT NULL,
        byte_offset INTEGER NOT NULL,
        anchor TEXT NOT NULL
    );
    ",
), (
    2,
    "
    CREATE TABLE project_groups (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (length(name) BETWEEN 1 AND 120)
    );
    CREATE TABLE project_group_members (
        group_id TEXT NOT NULL REFERENCES project_groups(id) ON DELETE CASCADE,
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        PRIMARY KEY (group_id, project_id)
    );
    ",
), (
    3,
    "
    ALTER TABLE worktrees ADD COLUMN live_capture INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE inbox (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        capture_id TEXT NOT NULL UNIQUE,
        provider TEXT NOT NULL,
        worktree_id TEXT NOT NULL REFERENCES worktrees(id) ON DELETE CASCADE,
        authorization_generation INTEGER NOT NULL,
        received_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
        envelope_version INTEGER NOT NULL,
        payload TEXT NOT NULL CHECK (json_valid(payload))
    );
    ",
), (
    4,
    "
    -- Historical search (issue #10 section 6): a derived projection over already retained, already
    -- redacted events. Every event is marked indexed (even when it yields no document) so coverage is
    -- exact; rows are purged with their worktree and never rebuilt from provider history.
    CREATE TABLE search_indexed (
        event_key TEXT PRIMARY KEY,
        worktree_id TEXT NOT NULL
    );
    CREATE INDEX search_indexed_worktree ON search_indexed(worktree_id);
    CREATE VIRTUAL TABLE search_fts USING fts5(
        text,
        event_key UNINDEXED, worktree_id UNINDEXED, field UNINDEXED, provider UNINDEXED,
        session UNINDEXED, path UNINDEXED, occurred_at UNINDEXED,
        tokenize = 'unicode61 remove_diacritics 2'
    );
    ",
), (
    5,
    "
    -- High-water mark of the search index per worktree: events are indexed in rowid order, so
    -- 'what is pending' is a range scan instead of an anti-join over the whole history.
    CREATE TABLE search_progress (
        worktree_id TEXT PRIMARY KEY,
        last_rowid INTEGER NOT NULL
    );
    ",
)];

pub struct Store {
    pub(crate) conn: Connection,
}

/// Default private data root; `WAI_DATA_ROOT` overrides (tests, portability).
pub fn data_root() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("WAI_DATA_ROOT") {
        return Ok(PathBuf::from(p));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| Error::Invalid("HOME is not set".into()))?;
    let home = PathBuf::from(home);
    Ok(if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Wai")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("wai")
    })
}

#[cfg(unix)]
fn private_dir(p: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(p)?;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}
#[cfg(not(unix))]
fn private_dir(p: &Path) -> Result<()> {
    Ok(std::fs::create_dir_all(p)?)
}

/// Create the database file owner-only before SQLite opens it, so the -wal and -shm sidecars inherit
/// the restrictive mode, and tighten a file left over from an earlier build.
#[cfg(unix)]
fn private_file(p: &Path) -> Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(p)?;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))?;
    for ext in ["-wal", "-shm"] {
        let mut side = p.as_os_str().to_owned();
        side.push(ext);
        let side = PathBuf::from(side);
        if side.exists() {
            std::fs::set_permissions(&side, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}
#[cfg(not(unix))]
fn private_file(_p: &Path) -> Result<()> {
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub project_id: String,
    pub worktree_id: String,
    pub newly_registered: bool,
}

#[cfg(unix)]
fn path_bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}
#[cfg(not(unix))]
fn path_bytes(p: &Path) -> Vec<u8> {
    p.to_string_lossy().into_owned().into_bytes()
}

#[cfg(unix)]
fn bytes_path(b: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(b))
}
#[cfg(not(unix))]
fn bytes_path(b: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&b).into_owned())
}

impl Store {
    pub fn open(root: &Path) -> Result<Store> {
        private_dir(root)?;
        let db = root.join("wai.sqlite3");
        private_file(&db)?;
        let conn = Connection::open(&db)?;
        let store = Self::init(conn)?;
        private_file(&db)?; // sidecars created by WAL mode
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // Deleted evidence must not stay readable in freed pages (clear / remove promise deletion).
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_millis(2000))?;
        let mut s = Store { conn };
        s.migrate()?;
        Ok(s)
    }

    fn migrate(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')));",
        )?;
        let current: i64 = self.conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
        let newest = MIGRATIONS.last().map_or(0, |m| m.0);
        if current > newest {
            return Err(Error::Invalid(format!("database schema {current} is newer than this build ({newest})")));
        }
        for (v, sql) in MIGRATIONS.iter().filter(|m| m.0 > current) {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute_batch(sql)?;
            tx.execute("INSERT INTO schema_migrations(version) VALUES (?1)", [v])?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Cap the database file size (also used to simulate a full disk in tests). When the cap is
    /// reached, writes fail with a storage error and nothing already committed is touched.
    pub fn set_size_limit_bytes(&self, bytes: u64) -> Result<()> {
        let page: i64 = self.conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        let pages = (bytes as i64 / page).max(1);
        self.conn.query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(()))?;
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?)
    }

    /// Register a checkout. Requires explicit confirmation; nothing is persisted otherwise.
    pub fn register(&mut self, loc: &RepoLocation, confirmed: bool) -> Result<Registration> {
        let common = path_bytes(&loc.common_dir);
        let top = path_bytes(&loc.toplevel);
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT p.id, w.id FROM worktrees w JOIN projects p ON p.id = w.project_id WHERE w.toplevel = ?1",
                [&top],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((project_id, worktree_id)) = existing {
            return Ok(Registration { project_id, worktree_id, newly_registered: false });
        }
        if !confirmed {
            return Err(Error::Invalid("registration requires explicit confirmation".into()));
        }
        let project_id: String = match tx
            .query_row("SELECT id FROM projects WHERE common_dir = ?1", [&common], |r| r.get(0))
            .optional()?
        {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                tx.execute("INSERT INTO projects(id, common_dir) VALUES (?1, ?2)", params![id, common])?;
                id
            }
        };
        let worktree_id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO worktrees(id, project_id, toplevel) VALUES (?1, ?2, ?3)",
            params![worktree_id, project_id, top],
        )?;
        tx.commit()?;
        Ok(Registration { project_id, worktree_id, newly_registered: true })
    }

    /// Create a logical group. Groups do not own repositories or history.
    pub fn create_group(&mut self, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("group name must not be empty".into()));
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.conn
            .execute("INSERT INTO project_groups(id, name) VALUES (?1, ?2)", params![id, name])
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => Error::Invalid(format!("group '{name}' already exists")),
                other => other.into(),
            })?;
        Ok(id)
    }

    fn group_id(&self, name: &str) -> Result<String> {
        self.conn
            .query_row("SELECT id FROM project_groups WHERE name = ?1", [name.trim()], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::Invalid(format!("no group named '{name}'")))
    }

    /// Delete only the group and its membership links; projects, worktrees and history are kept.
    pub fn delete_group(&mut self, name: &str) -> Result<()> {
        let id = self.group_id(name)?;
        self.conn.execute("DELETE FROM project_groups WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn add_to_group(&mut self, name: &str, project_id: &str) -> Result<bool> {
        let gid = self.group_id(name)?;
        Ok(self.conn.execute("INSERT INTO project_group_members(group_id, project_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING", params![gid, project_id])? == 1)
    }

    pub fn remove_from_group(&mut self, name: &str, project_id: &str) -> Result<bool> {
        let gid = self.group_id(name)?;
        Ok(self.conn.execute("DELETE FROM project_group_members WHERE group_id = ?1 AND project_id = ?2", params![gid, project_id])? == 1)
    }

    /// (group name, member project ids), names sorted.
    pub fn groups(&self) -> Result<Vec<(String, Vec<String>)>> {
        let mut st = self.conn.prepare(
            "SELECT g.name, m.project_id FROM project_groups g LEFT JOIN project_group_members m ON m.group_id = g.id ORDER BY g.name COLLATE NOCASE, m.project_id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?;
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for r in rows {
            let (n, p) = r?;
            match out.last_mut() {
                Some(l) if l.0 == n => l.1.extend(p),
                _ => out.push((n, p.into_iter().collect())),
            }
        }
        Ok(out)
    }

    /// Registered worktrees of all member projects: (project id, worktree id, toplevel).
    pub fn group_worktrees(&self, name: &str) -> Result<Vec<(String, String, PathBuf)>> {
        let gid = self.group_id(name)?;
        let mut st = self.conn.prepare(
            "SELECT w.project_id, w.id, w.toplevel FROM worktrees w JOIN project_group_members m ON m.project_id = w.project_id WHERE m.group_id = ?1 ORDER BY w.toplevel",
        )?;
        let rows = st.query_map([gid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?)))?;
        let mut out = Vec::new();
        for r in rows {
            let (p, w, t) = r?;
            out.push((p, w, bytes_path(t)));
        }
        Ok(out)
    }

    pub fn list_worktrees(&self) -> Result<Vec<(String, String, Vec<u8>)>> {
        let mut st = self.conn.prepare("SELECT id, project_id, toplevel FROM worktrees ORDER BY rowid")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Worktrees currently eligible for historical collection (not paused, collection on).
    pub fn authorized_worktrees(&self) -> Result<Vec<(String, PathBuf)>> {
        let mut st = self.conn.prepare("SELECT id, toplevel FROM worktrees WHERE paused = 0 AND collect_history = 1")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut out = Vec::new();
        for r in rows {
            let (id, b) = r?;
            out.push((id, bytes_path(b)));
        }
        Ok(out)
    }

    /// Latest generation of a stream for a provider locator: (stream id, generation number).
    pub fn latest_stream(&self, provider: &str, locator: &Path) -> Result<Option<(String, u64)>> {
        let loc = path_bytes(locator);
        let mut st = self.conn.prepare("SELECT id, generation FROM source_streams WHERE provider=?1 AND locator=?2")?;
        let rows = st.query_map(params![provider, loc], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut best: Option<(String, u64)> = None;
        for r in rows {
            let (id, g) = r?;
            let n = g.trim_start_matches('g').parse::<u64>().unwrap_or(0);
            if best.as_ref().is_none_or(|b| n > b.1) {
                best = Some((id, n));
            }
        }
        Ok(best)
    }

    pub fn get_or_create_stream(&mut self, provider: &str, locator: &Path, generation: &str) -> Result<String> {
        let loc = path_bytes(locator);
        let id = uuid::Uuid::new_v4().to_string();
        // Atomic upsert: concurrent importers converge on one stream row instead of racing check-then-insert.
        self.conn.execute(
            "INSERT INTO source_streams(id, provider, locator, generation) VALUES (?1,?2,?3,?4) ON CONFLICT(provider, locator, generation) DO NOTHING",
            params![id, provider, loc, generation],
        )?;
        Ok(self.conn.query_row(
            "SELECT id FROM source_streams WHERE provider=?1 AND locator=?2 AND generation=?3",
            params![provider, loc, generation],
            |r| r.get(0),
        )?)
    }

    /// Open an existing database for a short-lived hook invocation: no migration, no directory
    /// creation, short busy timeout. Fails if the database is missing or not at the expected schema.
    pub fn open_for_capture(root: &Path) -> Result<Store> {
        let db = root.join("wai.sqlite3");
        if !db.exists() {
            return Err(Error::Invalid("no database".into()));
        }
        let conn = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(std::time::Duration::from_millis(150))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let s = Store { conn };
        if s.schema_version()? != MIGRATIONS.last().map_or(0, |m| m.0) {
            return Err(Error::Invalid("schema version mismatch".into()));
        }
        Ok(s)
    }

    pub fn worktree_top(&self, worktree_id: &str) -> Result<Option<PathBuf>> {
        Ok(self.conn.query_row("SELECT toplevel FROM worktrees WHERE id=?1", [worktree_id], |r| r.get::<_, Vec<u8>>(0)).optional()?.map(bytes_path))
    }

    pub fn set_live_capture(&mut self, worktree_id: &str, on: bool) -> Result<()> {
        self.conn.execute("UPDATE worktrees SET live_capture = ?2 WHERE id = ?1", params![worktree_id, on as i64])?;
        Ok(())
    }

    /// Worktree eligible for live capture containing `cwd`: (worktree id, authorization generation).
    pub fn live_scope(&self, cwd: &Path) -> Result<Option<(String, i64)>> {
        let c = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let mut st = self.conn.prepare("SELECT id, toplevel, authorization_generation FROM worktrees WHERE live_capture = 1 AND paused = 0")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?)))?;
        let mut best: Option<(String, usize, i64)> = None;
        for r in rows {
            let (id, top, g) = r?;
            let top = bytes_path(top);
            if c.starts_with(&top) && best.as_ref().is_none_or(|b| top.components().count() > b.1) {
                best = Some((id, top.components().count(), g));
            }
        }
        Ok(best.map(|b| (b.0, b.2)))
    }

    /// Persist one bounded, already-filtered hook envelope. Returns false for a duplicate.
    pub fn inbox_insert(&mut self, capture_id: &str, provider: &str, worktree_id: &str, generation: i64, payload: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT INTO inbox(capture_id, provider, worktree_id, authorization_generation, envelope_version, payload) VALUES (?1,?2,?3,?4,1,?5) ON CONFLICT(capture_id) DO NOTHING",
            params![capture_id, provider, worktree_id, generation, payload],
        )? == 1)
    }

    /// Pending inbox rows, oldest first, whose authorization generation is still current.
    /// Rows from an older generation (cleared/revoked since capture) are deleted, never imported.
    pub fn inbox_pending(&mut self, limit: usize) -> Result<Vec<InboxRow>> {
        self.conn.execute(
            "DELETE FROM inbox WHERE authorization_generation <> (SELECT authorization_generation FROM worktrees w WHERE w.id = inbox.worktree_id)",
            [],
        )?;
        let mut st = self.conn.prepare("SELECT id, provider, worktree_id, payload FROM inbox ORDER BY id LIMIT ?1")?;
        let rows = st.query_map([limit as i64], |r| Ok(InboxRow { id: r.get(0)?, provider: r.get(1)?, worktree_id: r.get(2)?, payload: r.get(3)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Idempotently ingest one record with its events and advance the checkpoint in ONE transaction.
    pub fn ingest_record(&mut self, rec: &RecordInput<'_>) -> Result<IngestOutcome> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rkey = identity::source_record_key(rec.stream_id, rec.generation, rec.ordinal, rec.locator_kind);
        let record_new = tx.execute(
            "INSERT INTO source_records(key, stream_id, ordinal, byte_offset, worktree_id) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(key) DO NOTHING",
            params![rkey, rec.stream_id, rec.ordinal as i64, rec.byte_offset as i64, rec.worktree_id],
        )? == 1;
        let mut out = IngestOutcome { record_new, ..Default::default() };
        for ev in &rec.events {
            let ekey = identity::event_key(&rkey, ev.extraction_key, ev.revision);
            let n = tx.execute(
                "INSERT INTO events(key, record_key, extraction_key, revision, kind, occurred_at, payload) VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(key) DO NOTHING",
                params![ekey, rkey, ev.extraction_key, ev.revision as i64, ev.kind, ev.occurred_at, ev.payload],
            )?;
            out.events_new += n;
            out.events_seen += 1;
        }
        tx.execute(
            "INSERT INTO source_checkpoints(stream_id, committed_ordinal, byte_offset, anchor) VALUES (?1,?2,?3,?4)
             ON CONFLICT(stream_id) DO UPDATE SET committed_ordinal=MAX(committed_ordinal, excluded.committed_ordinal),
               byte_offset=excluded.byte_offset, anchor=excluded.anchor
             WHERE excluded.committed_ordinal >= committed_ordinal",
            params![rec.stream_id, rec.ordinal as i64, rec.next_offset as i64, rec.anchor],
        )?;
        if let Some(id) = rec.ack_inbox {
            tx.execute("DELETE FROM inbox WHERE id = ?1", [id])?; // atomic with the events it produced
        }
        tx.commit()?;
        Ok(out)
    }

    pub fn checkpoint(&self, stream_id: &str) -> Result<Option<(u64, u64, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT committed_ordinal, byte_offset, anchor FROM source_checkpoints WHERE stream_id=?1",
                [stream_id],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64, r.get(2)?)),
            )
            .optional()?)
    }

    /// All events of a worktree with their stream position, in stream order.
    pub fn events_detailed(&self, worktree_id: &str) -> Result<Vec<EventRow>> {
        let mut st = self.conn.prepare(
            "SELECT e.key, e.kind, r.stream_id, r.ordinal, e.payload FROM events e JOIN source_records r ON r.key=e.record_key
             WHERE r.worktree_id=?1 ORDER BY r.stream_id, r.ordinal, e.rowid",
        )?;
        let rows = st.query_map([worktree_id], |r| {
            let payload: String = r.get(4)?;
            Ok(EventRow { key: r.get(0)?, kind: r.get(1)?, stream_id: r.get(2)?, ordinal: r.get::<_, i64>(3)? as u64, payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null) })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Events for inspection and graphs: only the kinds the evidence rules read, with long prompt and
    /// statement text capped (only the first line is ever shown), optionally limited to a time window
    /// (Unix seconds, inclusive). Events with no usable time (for example hook captures) are always kept,
    /// and so are the prompts of every session that has an event in the window, whatever their time, so
    /// task context is never lost to the window. Ordered like [`Store::events_detailed`].
    pub fn events_compact(&self, worktree_id: &str, since: Option<i64>, until: Option<i64>) -> Result<Vec<EventRow>> {
        let secs = "CAST(strftime('%s', e.occurred_at) AS INTEGER)";
        let sql = format!(
            "SELECT e.key, e.kind, r.stream_id, r.ordinal,
                    CASE WHEN e.kind IN ('message.user','message.agent') AND length(e.payload) > 4096
                         THEN json_set(e.payload, '$.text', substr(COALESCE(json_extract(e.payload,'$.text'),''), 1, 1000))
                         ELSE e.payload END
             FROM events e JOIN source_records r ON r.key=e.record_key
             WHERE r.worktree_id=?1
               AND e.kind IN ('message.user','message.agent','file.edit.requested','file.edit.completed','tool.completed','tool.requested','command.requested','command.completed')
               AND (?2 IS NULL OR {secs} IS NULL OR {secs} >= ?2)
               AND (?3 IS NULL OR {secs} IS NULL OR {secs} <= ?3)
             ORDER BY r.stream_id, r.ordinal, e.rowid"
        );
        let mut st = self.conn.prepare(&sql)?;
        let map = |r: &rusqlite::Row| -> rusqlite::Result<EventRow> {
            let payload: String = r.get(4)?;
            Ok(EventRow { key: r.get(0)?, kind: r.get(1)?, stream_id: r.get(2)?, ordinal: r.get::<_, i64>(3)? as u64, payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null) })
        };
        let mut rows: Vec<EventRow> = st.query_map(params![worktree_id, since, until], map)?.collect::<std::result::Result<_, _>>()?;
        if since.is_some() || until.is_some() {
            // task context: prompts of the sessions involved, whenever they were written
            let have: std::collections::HashSet<String> = rows.iter().map(|e| e.key.clone()).collect();
            let mut streams: Vec<String> = rows.iter().map(|e| e.stream_id.clone()).collect();
            streams.sort();
            streams.dedup();
            for chunk in streams.chunks(400) {
                let ph = (0..chunk.len()).map(|i| format!("?{}", i + 2)).collect::<Vec<_>>().join(",");
                let mut st = self.conn.prepare(&format!(
                    "SELECT e.key, e.kind, r.stream_id, r.ordinal,
                            CASE WHEN length(e.payload) > 4096 THEN json_set(e.payload, '$.text', substr(COALESCE(json_extract(e.payload,'$.text'),''), 1, 1000)) ELSE e.payload END
                     FROM events e JOIN source_records r ON r.key=e.record_key
                     WHERE r.worktree_id=?1 AND e.kind='message.user' AND r.stream_id IN ({ph})"
                ))?;
                let mut ps: Vec<rusqlite::types::Value> = vec![worktree_id.to_string().into()];
                ps.extend(chunk.iter().map(|c| rusqlite::types::Value::Text(c.clone())));
                for e in st.query_map(rusqlite::params_from_iter(ps), map)? {
                    let e = e?;
                    if !have.contains(&e.key) {
                        rows.push(e);
                    }
                }
            }
            rows.sort_by(|a, b| (&a.stream_id, a.ordinal).cmp(&(&b.stream_id, b.ordinal)));
        }
        Ok(rows)
    }

    /// Events for the session overview: display events in full, every other event as its key only
    /// (enough to locate a change's evidence in its session). Far lighter than [`Store::events_detailed`].
    pub fn events_for_sessions(&self, worktree_id: &str, recent: Option<usize>) -> Result<Vec<EventRow>> {
        // `recent` keeps only the sessions (streams) with the latest activity, so the terminal view does not
        // hold the whole history; the CLI listing passes None and shows everything.
        let limit: i64 = recent.map(|n| n as i64).unwrap_or(-1);
        let mut st = self.conn.prepare(
            "SELECT e.key, e.kind, r.stream_id, r.ordinal,
                    CASE WHEN e.kind IN ('message.user','message.agent','file.edit.requested','file.edit.completed','command.completed')
                           OR (e.kind='tool.completed' AND COALESCE(json_extract(e.payload,'$.outcome'),'') IN ('denied','failed'))
                         THEN e.payload ELSE 'null' END
             FROM events e JOIN source_records r ON r.key=e.record_key
             WHERE r.worktree_id=?1
               AND r.stream_id IN (SELECT r2.stream_id FROM events e2 JOIN source_records r2 ON r2.key=e2.record_key
                                   WHERE r2.worktree_id=?1 GROUP BY r2.stream_id
                                   ORDER BY MAX(COALESCE(e2.occurred_at,'')) DESC, MAX(e2.rowid) DESC LIMIT ?2)
             ORDER BY r.stream_id, r.ordinal, e.rowid",
        )?;
        let rows = st.query_map(params![worktree_id, limit], |r| {
            let payload: String = r.get(4)?;
            Ok(EventRow { key: r.get(0)?, kind: r.get(1)?, stream_id: r.get(2)?, ordinal: r.get::<_, i64>(3)? as u64, payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null) })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Provider-reported time of each event as Unix seconds; None when the provider gave no usable time
    /// (for example events captured by a hook). SQLite parses ISO-8601 including offsets.
    pub fn event_epochs(&self, worktree_id: &str) -> Result<std::collections::HashMap<String, Option<i64>>> {
        let mut st = self.conn.prepare(
            "SELECT e.key, CAST(strftime('%s', e.occurred_at) AS INTEGER) FROM events e JOIN source_records r ON r.key=e.record_key WHERE r.worktree_id=?1",
        )?;
        let rows = st.query_map([worktree_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Event kinds in storage order, for tests and `wai events`.
    pub fn event_rows(&self, worktree_id: Option<&str>) -> Result<Vec<(String, String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT e.kind, COALESCE(e.extraction_key,''), e.payload FROM events e JOIN source_records r ON r.key=e.record_key
             WHERE (?1 IS NULL OR r.worktree_id=?1) ORDER BY r.stream_id, r.ordinal, e.rowid",
        )?;
        let rows = st.query_map([worktree_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn count(&self, table: &str) -> Result<i64> {
        const TABLES: &[&str] = &["projects", "worktrees", "source_streams", "source_records", "events", "artifacts", "source_checkpoints", "inbox", "search_indexed", "search_fts", "search_progress"];
        if !TABLES.contains(&table) {
            return Err(Error::Invalid(format!("unknown table {table}")));
        }
        Ok(self.conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
    }

    /// Remove all collected content for a worktree and **disable** further collection until the user
    /// explicitly re-enables it. Checkpoints of the affected streams are removed too, so a later
    /// explicit re-import is complete rather than silently resuming past purged records.
    pub fn clear_worktree(&mut self, worktree_id: &str) -> Result<()> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM source_checkpoints WHERE stream_id IN (SELECT DISTINCT stream_id FROM source_records WHERE worktree_id=?1)",
            [worktree_id],
        )?;
        tx.execute("DELETE FROM source_records WHERE worktree_id=?1", [worktree_id])?;
        tx.execute("DELETE FROM artifacts WHERE worktree_id=?1", [worktree_id])?;
        tx.execute("DELETE FROM inbox WHERE worktree_id=?1", [worktree_id])?;
        tx.execute("DELETE FROM search_fts WHERE worktree_id=?1", [worktree_id])?;
        tx.execute("DELETE FROM search_indexed WHERE worktree_id=?1", [worktree_id])?;
        tx.execute("DELETE FROM search_progress WHERE worktree_id=?1", [worktree_id])?;
        tx.execute(
            "UPDATE worktrees SET authorization_generation = authorization_generation + 1, collect_history = 0, live_capture = 0 WHERE id=?1",
            [worktree_id],
        )?;
        tx.execute("DELETE FROM source_streams WHERE id NOT IN (SELECT stream_id FROM source_records)", [])?;
        tx.commit()?;
        self.scrub()
    }

    /// Rewrite the database file and truncate the write-ahead log, so deleted text (including the FTS
    /// index's old segments) does not linger in free pages or in `-wal`. Cost grows with the database
    /// size, which is acceptable for an explicit `clear` / `remove`.
    fn scrub(&self) -> Result<()> {
        // FTS5 keeps deleted entries in old index segments until they are merged away.
        self.conn.execute("INSERT INTO search_fts(search_fts) VALUES('optimize')", [])?;
        self.conn.execute_batch("VACUUM")?;
        self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    pub fn set_paused(&mut self, worktree_id: &str, paused: bool) -> Result<()> {
        self.conn.execute("UPDATE worktrees SET paused = ?2 WHERE id = ?1", params![worktree_id, paused as i64])?;
        Ok(())
    }

    pub fn set_collect_history(&mut self, worktree_id: &str, on: bool) -> Result<()> {
        self.conn.execute("UPDATE worktrees SET collect_history = ?2 WHERE id = ?1", params![worktree_id, on as i64])?;
        Ok(())
    }

    /// Unregister a checkout and delete everything collected for it. The project is removed with
    /// its last worktree. Group membership of a removed project disappears; groups remain.
    pub fn remove_worktree(&mut self, worktree_id: &str) -> Result<()> {
        self.clear_worktree(worktree_id)?;
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let project: Option<String> = tx.query_row("SELECT project_id FROM worktrees WHERE id=?1", [worktree_id], |r| r.get(0)).optional()?;
        tx.execute("DELETE FROM worktrees WHERE id=?1", [worktree_id])?;
        if let Some(p) = project {
            tx.execute("DELETE FROM projects WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM worktrees WHERE project_id=?1)", [p])?;
        }
        tx.commit()?;
        self.scrub()
    }

    pub fn inbox_len(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM inbox", [], |r| r.get(0))?)
    }

    /// Per-worktree state for `wai status`: (worktree id, toplevel, paused, history, live, events, pending inbox).
    pub fn scope_status(&self) -> Result<Vec<ScopeStatus>> {
        let mut st = self.conn.prepare(
            "SELECT w.id, w.toplevel, w.paused, w.collect_history, w.live_capture,
               (SELECT COUNT(*) FROM events e JOIN source_records r ON r.key=e.record_key WHERE r.worktree_id=w.id),
               (SELECT COUNT(*) FROM inbox i WHERE i.worktree_id=w.id)
             FROM worktrees w ORDER BY w.rowid",
        )?;
        let rows = st.query_map([], |r| {
            Ok(ScopeStatus { worktree_id: r.get(0)?, toplevel: bytes_path(r.get(1)?), paused: r.get::<_, i64>(2)? != 0, history: r.get::<_, i64>(3)? != 0, live: r.get::<_, i64>(4)? != 0, events: r.get(5)?, pending: r.get(6)? })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[derive(Debug, Clone)]
pub struct EventRow {
    pub key: String,
    pub kind: String,
    pub stream_id: String,
    pub ordinal: u64,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct InboxRow {
    pub id: i64,
    pub provider: String,
    pub worktree_id: String,
    pub payload: String,
}

#[derive(Debug, Clone)]
pub struct ScopeStatus {
    pub worktree_id: String,
    pub toplevel: PathBuf,
    pub paused: bool,
    pub history: bool,
    pub live: bool,
    pub events: i64,
    pub pending: i64,
}

pub struct EventInput<'a> {
    pub extraction_key: Option<&'a str>,
    pub revision: u64,
    pub kind: &'a str,
    pub occurred_at: Option<&'a str>,
    pub payload: &'a str,
}

pub struct RecordInput<'a> {
    pub stream_id: &'a str,
    pub generation: &'a str,
    pub ordinal: u64,
    pub locator_kind: &'a str,
    pub byte_offset: u64,
    pub next_offset: u64,
    pub anchor: &'a str,
    pub worktree_id: Option<&'a str>,
    pub ack_inbox: Option<i64>,
    pub events: Vec<EventInput<'a>>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct IngestOutcome {
    pub record_new: bool,
    pub events_new: usize,
    pub events_seen: usize,
}
