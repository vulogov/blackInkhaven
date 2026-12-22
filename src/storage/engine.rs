//! DuckDB-backed primitive stores: thread-safe connection pool plus two
//! tables — `blobs` (raw bytes per UUID/string key) and `json_docs`
//! (one JSON document per UUID with a logical key field for secondary
//! lookups).
//!
//! This module is the absorbed equivalent of bdslib's
//! `storageengine.rs` + `datastorage.rs`. The differences from the
//! original:
//!
//! - Returns `anyhow::Result` instead of `easy_error::Result`.
//! - No `rust_dynamic::value::Value` bridge; we pull `Vec<u8>` /
//!   `String` directly out of `duckdb::types::Value`.
//! - No shared `ScheduledThreadPool` — r2d2's per-pool default is
//!   fine for inkhaven's one-process / one-store usage.
//! - String-key blob helpers are gone (never reached from inkhaven).
//! - `JsonStorageConfig.key_field` is gone too (we always use the
//!   default key — that's the only mode inkhaven ever invoked).

use anyhow::{anyhow, Result};
use duckdb::{types::Value as DuckValue, DuckdbConnectionManager};
use r2d2::Pool;
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

// ── offline configuration ───────────────────────────────────────────

/// The DuckDB extensions inkhaven's SQL needs, all compiled into the binary
/// (`core_functions` always; `json` through the crate feature). Nothing else
/// may be loaded. (Read by the test that holds the build to it.)
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const LINKED_EXTENSIONS: &[&str] = &["core_functions", "json"];

/// Every DuckDB database inkhaven opens is opened with this: no extension is
/// ever auto-installed (downloaded from extensions.duckdb.org) or auto-loaded
/// (from `~/.duckdb/extensions`), and no community extension is allowed. The
/// extensions the stores need are statically linked ([`LINKED_EXTENSIONS`]);
/// a query that needed any other one fails at once with an error instead of
/// reaching for the network.
pub(crate) fn offline_config() -> Result<duckdb::Config> {
    duckdb::Config::default()
        .enable_autoload_extension(false)
        .and_then(|c| c.with("autoinstall_known_extensions", "false"))
        .and_then(|c| c.with("allow_community_extensions", "false"))
        .map_err(|e| anyhow!("DuckDB offline configuration: {e}"))
}

// ── StorageEngine ────────────────────────────────────────────────────

/// Thin wrapper over an r2d2-pooled DuckDB connection. Cloneable; all
/// clones share the same pool.
pub struct StorageEngine {
    pool: Pool<DuckdbConnectionManager>,
}

impl StorageEngine {
    /// Open or create the DuckDB database at `path`, run `init_sql` once
    /// to set up the schema, and return a connection pool of `pool_size`
    /// connections.
    pub fn new<P: AsRef<Path>>(path: P, init_sql: &str, pool_size: u32) -> Result<Self> {
        let manager = DuckdbConnectionManager::file_with_flags(path, offline_config()?)
            .map_err(|e| anyhow!("failed to create connection manager: {e}"))?;

        let pool = Pool::builder()
            .max_size(pool_size)
            .build(manager)
            .map_err(|e| anyhow!("failed to initialize connection pool: {e}"))?;

        {
            let conn = pool
                .get()
                .map_err(|e| anyhow!("could not get init connection: {e}"))?;
            conn.execute_batch(init_sql)
                .map_err(|e| anyhow!("initialization SQL failed: {e}"))?;
        }

        Ok(Self { pool })
    }

    /// Open like [`StorageEngine::new`], then stamp or verify a schema-version
    /// anchor (M4, 3.0.0 freeze). Direct-engine feature stores that own their
    /// own tables call this so a *future* binary can detect — and refuse — an
    /// on-disk shape newer than it understands, instead of silently misreading
    /// it. (`JsonStorage` manages its own `_inkhaven_schema`; this is for the
    /// feature stores that talk to the engine directly.) All feature stores are
    /// stamped `1` at the freeze; a later schema change bumps that store's
    /// number and adds a migration in the `v < current` arm below.
    pub fn new_versioned<P: AsRef<Path>>(
        path: P,
        init_sql: &str,
        pool_size: u32,
        schema_version: i64,
    ) -> Result<Self> {
        let engine = Self::new(path, init_sql, pool_size)?;
        engine.ensure_schema_version(schema_version)?;
        Ok(engine)
    }

    /// Open like [`StorageEngine::new_versioned`], then bring an older on-disk
    /// schema forward. `migrations` are `(to_version, statements)` in ascending
    /// order; every step whose `to_version` is above the stamped version runs,
    /// then the store is stamped `current`. A store newer than `current` is
    /// refused, as before.
    ///
    /// Each statement MUST be idempotent (`ADD COLUMN IF NOT EXISTS`, `CREATE
    /// INDEX IF NOT EXISTS`): a brand-new database is created by `init_sql`
    /// already in the current shape, and a store with no version anchor at all
    /// (a pre-freeze project) is indistinguishable from one, so every step is
    /// applied to both and has to be a no-op where the shape is already there.
    /// Forward-only and non-destructive by convention — add, never drop.
    pub fn new_migrating<P: AsRef<Path>>(
        path: P,
        init_sql: &str,
        pool_size: u32,
        current: i64,
        migrations: &[(i64, &[&str])],
    ) -> Result<Self> {
        let engine = Self::new(path, init_sql, pool_size)?;
        engine.execute(
            "CREATE TABLE IF NOT EXISTS _inkhaven_schema (
                singleton INTEGER NOT NULL PRIMARY KEY,
                version   BIGINT  NOT NULL
            )",
        )?;
        let on_disk = engine.schema_version()?;
        if let Some(v) = on_disk {
            if v > current {
                return Err(anyhow!(
                    "store schema is v{v}, but this inkhaven only supports v{current} — \
                     upgrade inkhaven to open this project"
                ));
            }
        }
        let from = on_disk.unwrap_or(0);
        for (to, statements) in migrations {
            if *to > from && *to <= current {
                for sql in *statements {
                    engine
                        .execute(sql)
                        .map_err(|e| anyhow!("schema migration to v{to} failed: {e}"))?;
                }
            }
        }
        if on_disk != Some(current) {
            engine.execute_with(
                "INSERT INTO _inkhaven_schema (singleton, version) VALUES (1, ?) \
                 ON CONFLICT (singleton) DO UPDATE SET version = excluded.version",
                &[&current],
            )?;
        }
        Ok(engine)
    }

    /// The stamped schema version, or `None` for a store with no anchor row.
    pub fn schema_version(&self) -> Result<Option<i64>> {
        let rows = self.select_all("SELECT version FROM _inkhaven_schema WHERE singleton = 1")?;
        Ok(rows.into_iter().next().and_then(|r| r.into_iter().next()).and_then(|v| match v {
            DuckValue::BigInt(v) => Some(v),
            DuckValue::Int(v) => Some(v as i64),
            DuckValue::HugeInt(v) => Some(v as i64),
            _ => None,
        }))
    }

    /// Create the `_inkhaven_schema` anchor if absent and stamp `current`;
    /// error if the store was written by a schema *newer* than `current` so an
    /// old binary fails loudly rather than misreading a shape it can't parse. A
    /// store with no anchor (pre-freeze project) is stamped with `current`.
    pub fn ensure_schema_version(&self, current: i64) -> Result<()> {
        self.execute(
            "CREATE TABLE IF NOT EXISTS _inkhaven_schema (
                singleton INTEGER NOT NULL PRIMARY KEY,
                version   BIGINT  NOT NULL
            )",
        )?;
        let rows =
            self.select_all("SELECT version FROM _inkhaven_schema WHERE singleton = 1")?;
        let on_disk = rows
            .into_iter()
            .next()
            .and_then(|r| r.into_iter().next())
            .and_then(|v| match v {
                DuckValue::BigInt(v) => Some(v),
                DuckValue::Int(v) => Some(v as i64),
                DuckValue::HugeInt(v) => Some(v as i64),
                _ => None,
            });
        match on_disk {
            Some(v) if v > current => Err(anyhow!(
                "store schema is v{v}, but this inkhaven only supports v{current} — \
                 upgrade inkhaven to open this project"
            )),
            Some(_) => Ok(()), // v <= current: nothing to migrate yet
            None => self.execute_with(
                "INSERT INTO _inkhaven_schema (singleton, version) VALUES (1, ?) \
                 ON CONFLICT (singleton) DO UPDATE SET version = excluded.version",
                &[&current],
            ),
        }
    }

    /// Run a `SELECT` and collect every row as a `Vec` of raw DuckDB
    /// values. Used for the tiny set of internal queries this module
    /// emits — callers `match` on the variants directly.
    pub fn select_all(&self, sql: &str) -> Result<Vec<Vec<DuckValue>>> {
        let conn = self
            .pool
            .get()
            .map_err(|e| anyhow!("pool checkout failed: {e}"))?;

        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| anyhow!("query preparation failed: {e}"))?;

        // duckdb-rs panics if `column_count` is read before the
        // statement has been executed, so query first and read the
        // column count off each row as it arrives.
        let rows = stmt
            .query_map([], |row| {
                let n = row.as_ref().column_count();
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    out.push(row.get::<_, DuckValue>(i)?);
                }
                Ok(out)
            })
            .map_err(|e| anyhow!("execution of select_all failed: {e}"))?;

        let mut results = Vec::new();
        for r in rows {
            results.push(r.map_err(|e| anyhow!("error fetching row: {e}"))?);
        }
        Ok(results)
    }

    /// Same as [`select_all`] but with positional parameters — for
    /// SELECTs that filter on an id/key value, so it binds rather than
    /// string-interpolating (no escaping, no injection surface).
    pub fn select_all_with(
        &self,
        sql: &str,
        args: &[&dyn duckdb::ToSql],
    ) -> Result<Vec<Vec<DuckValue>>> {
        let conn = self
            .pool
            .get()
            .map_err(|e| anyhow!("pool checkout failed: {e}"))?;
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| anyhow!("query preparation failed: {e}"))?;
        let rows = stmt
            .query_map(duckdb::params_from_iter(args.iter().copied()), |row| {
                let n = row.as_ref().column_count();
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    out.push(row.get::<_, DuckValue>(i)?);
                }
                Ok(out)
            })
            .map_err(|e| anyhow!("execution of select_all_with failed: {e}"))?;
        let mut results = Vec::new();
        for r in rows {
            results.push(r.map_err(|e| anyhow!("error fetching row: {e}"))?);
        }
        Ok(results)
    }

    /// Execute a DML statement (no result rows).
    pub fn execute(&self, sql: &str) -> Result<()> {
        let conn = self
            .pool
            .get()
            .map_err(|e| anyhow!("pool checkout failed: {e}"))?;
        conn.execute(sql, [])
            .map_err(|e| anyhow!("SQL execution failed: {e}"))?;
        Ok(())
    }

    /// Same as [`execute`] but with positional parameters. We use this
    /// for any statement that interpolates user-controlled bytes
    /// (BLOB writes), so the bytes never need hex encoding.
    pub fn execute_with(&self, sql: &str, args: &[&dyn duckdb::ToSql]) -> Result<()> {
        let conn = self
            .pool
            .get()
            .map_err(|e| anyhow!("pool checkout failed: {e}"))?;
        conn.execute(sql, duckdb::params_from_iter(args.iter().copied()))
            .map_err(|e| anyhow!("SQL execution failed: {e}"))?;
        Ok(())
    }

    /// Run several statements on a single pooled connection inside a DuckDB
    /// transaction. The closure receives that connection; if it returns `Err`
    /// (or panics-then-drops), the transaction is rolled back and the error
    /// propagated, so a DELETE-then-INSERT sequence never leaves half-state and a
    /// concurrent reader never observes the gap. On `Ok` it commits.
    pub fn transaction<T>(
        &self,
        f: impl FnOnce(&duckdb::Connection) -> Result<T>,
    ) -> Result<T> {
        let conn = self
            .pool
            .get()
            .map_err(|e| anyhow!("pool checkout failed: {e}"))?;
        conn.execute_batch("BEGIN TRANSACTION;")
            .map_err(|e| anyhow!("BEGIN failed: {e}"))?;
        match f(&conn) {
            Ok(v) => {
                conn.execute_batch("COMMIT;")
                    .map_err(|e| anyhow!("COMMIT failed: {e}"))?;
                Ok(v)
            }
            Err(e) => {
                // Best-effort rollback; the original error is what matters.
                let _ = conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    /// Force a DuckDB `CHECKPOINT` — drains WAL into the main `.db`
    /// file. Cheap when the WAL is empty (DuckDB short-circuits).
    /// Called from the background sync tick and the TUI shutdown
    /// path; per-save callers shouldn't invoke this directly because
    /// every commit is already durable.
    pub fn checkpoint(&self) -> Result<()> {
        self.execute("CHECKPOINT;")
    }

    /// DuckDB integrity check — returns `"ok"` on a healthy store, a `"corrupt
    /// table …"` string on a scan failure.
    ///
    /// DuckDB has **no** `PRAGMA integrity_check` (that is a SQLite-ism; earlier
    /// code inherited it from the bdslib→DuckDB migration and errored on every
    /// call). Instead we enumerate the store's user tables and full-scan each
    /// (`SELECT COUNT(*)`), which reads every data block and so surfaces
    /// block-level corruption as a read error. Cheap on healthy databases;
    /// scales with the row count. The health monitor's 15-min cadence accounts
    /// for that.
    pub fn integrity_check(&self) -> Result<String> {
        let tables = self.select_all(
            "SELECT table_name FROM information_schema.tables WHERE table_schema = 'main'",
        )?;
        for row in tables {
            let Some(DuckValue::Text(name)) = row.into_iter().next() else {
                continue;
            };
            // Table names come from information_schema (our own schema); quote to
            // be safe and full-scan.
            let quoted = name.replace('"', "\"\"");
            if let Err(e) = self.select_all(&format!("SELECT COUNT(*) FROM \"{quoted}\"")) {
                return Ok(format!("corrupt table {name}: {e}"));
            }
        }
        Ok("ok".to_string())
    }
}

// ── BlobStorage ──────────────────────────────────────────────────────

const BLOB_INIT_SQL: &str = "
    CREATE TABLE IF NOT EXISTS blobs (
        id         TEXT   NOT NULL PRIMARY KEY,
        created_at BIGINT NOT NULL,
        updated_at BIGINT NOT NULL,
        data       BLOB   NOT NULL
    );
";

/// Binary blob store keyed by UUID. Thread-safe (cloning yields a new
/// handle to the same pool).
#[derive(Clone)]
pub struct BlobStorage {
    engine: Arc<StorageEngine>,
}

impl BlobStorage {
    pub fn new<P: AsRef<Path>>(path: P, pool_size: u32) -> Result<Self> {
        let engine = StorageEngine::new(path, BLOB_INIT_SQL, pool_size)?;
        Ok(Self {
            engine: Arc::new(engine),
        })
    }

    /// Insert a new blob keyed by `id`. Errors if `id` already exists.
    pub fn add_blob_with_key(&self, id: Uuid, data: &[u8]) -> Result<()> {
        let ts = now_unix_secs();
        let id_str = id.to_string();
        self.engine.execute_with(
            "INSERT INTO blobs (id, created_at, updated_at, data) \
             VALUES (?, ?, ?, ?)",
            &[&id_str, &ts, &ts, &data],
        )
    }

    pub fn get_blob(&self, id: Uuid) -> Result<Option<Vec<u8>>> {
        let id_str = id.to_string();
        let rows = self
            .engine
            .select_all_with("SELECT data FROM blobs WHERE id = ?", &[&id_str])?;
        match rows.into_iter().next() {
            None => Ok(None),
            Some(row) => {
                let v = row
                    .into_iter()
                    .next()
                    .ok_or_else(|| anyhow!("blob row missing data column"))?;
                match v {
                    DuckValue::Blob(b) => Ok(Some(b)),
                    DuckValue::Null => Ok(None),
                    other => Err(anyhow!(
                        "unexpected blob column type: {other:?}"
                    )),
                }
            }
        }
    }

    /// 3.18 LI-2 — fetch many blobs in one round trip per chunk of
    /// 256 ids (`WHERE id IN (?, …)`, every id bound). Ids with no blob
    /// are simply absent from the map. The conlang model loader uses it
    /// to read a whole language book's paragraphs at once instead of one
    /// `SELECT` per paragraph.
    pub fn get_blobs(&self, ids: &[Uuid]) -> Result<HashMap<Uuid, Vec<u8>>> {
        let mut out = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(256) {
            let id_strs: Vec<String> = chunk.iter().map(|u| u.to_string()).collect();
            let placeholders = vec!["?"; id_strs.len()].join(", ");
            let sql = format!("SELECT id, data FROM blobs WHERE id IN ({placeholders})");
            let args: Vec<&dyn duckdb::ToSql> =
                id_strs.iter().map(|s| s as &dyn duckdb::ToSql).collect();
            for row in self.engine.select_all_with(&sql, &args)? {
                let mut cols = row.into_iter();
                let id = match cols.next() {
                    Some(DuckValue::Text(s)) => Uuid::parse_str(&s)
                        .map_err(|e| anyhow!("invalid UUID in blobs: {e}"))?,
                    other => return Err(anyhow!("blob row id column unexpected: {other:?}")),
                };
                match cols.next() {
                    Some(DuckValue::Blob(b)) => {
                        out.insert(id, b);
                    }
                    Some(DuckValue::Null) | None => {}
                    Some(other) => {
                        return Err(anyhow!("unexpected blob column type: {other:?}"))
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn update_blob(&self, id: Uuid, data: &[u8]) -> Result<()> {
        let ts = now_unix_secs();
        let id_str = id.to_string();
        self.engine.execute_with(
            "UPDATE blobs SET data = ?, updated_at = ? WHERE id = ?",
            &[&data, &ts, &id_str],
        )
    }

    pub fn drop_blob(&self, id: Uuid) -> Result<()> {
        let id_str = id.to_string();
        self.engine
            .execute_with("DELETE FROM blobs WHERE id = ?", &[&id_str])
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.engine.checkpoint()
    }

    /// 1.2.16+ Phase P.4 — DuckDB integrity check
    /// delegated to the underlying engine.
    pub fn integrity_check(&self) -> Result<String> {
        self.engine.integrity_check()
    }
}

// ── JsonStorage ──────────────────────────────────────────────────────

const JSON_INIT_SQL: &str = "
    CREATE TABLE IF NOT EXISTS json_docs (
        id         TEXT   NOT NULL PRIMARY KEY,
        created_at BIGINT NOT NULL,
        updated_at BIGINT NOT NULL,
        key        TEXT   NOT NULL,
        document   JSON   NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_json_docs_key ON json_docs (key);
    -- 1.3.37 (M9) — schema version anchor. One row; lets an older
    -- binary refuse a newer on-disk shape instead of silently dropping
    -- rows it can't parse, and gives future migrations a checkpoint.
    CREATE TABLE IF NOT EXISTS _inkhaven_schema (
        singleton INTEGER NOT NULL PRIMARY KEY,
        version   BIGINT  NOT NULL
    );
";

/// JSON document store keyed by UUID, with a `key` column used by
/// bdslib for secondary lookups. Inkhaven always uses the same key
/// (`"doc"`) for every record — the field is preserved purely for
/// on-disk compatibility with existing projects.
#[derive(Clone)]
pub struct JsonStorage {
    engine: Arc<StorageEngine>,
    default_key: Arc<String>,
}

impl JsonStorage {
    pub fn new<P: AsRef<Path>>(path: P, pool_size: u32, default_key: &str) -> Result<Self> {
        let engine = StorageEngine::new(path, JSON_INIT_SQL, pool_size)?;
        Ok(Self {
            engine: Arc::new(engine),
            default_key: Arc::new(default_key.to_string()),
        })
    }

    /// 1.3.37 (M9) — stamp or verify the on-disk schema version.
    /// Returns Err when the store was written by a *newer* inkhaven
    /// than this binary understands, so an old binary fails loudly
    /// rather than silently dropping rows whose JSON shape it can't
    /// parse. A store with no version row (pre-1.3.37 project) is
    /// stamped with `current`. Future schema changes bump `current`
    /// and add a migration step in the `v < current` arm.
    pub fn ensure_schema_version(&self, current: i64) -> Result<()> {
        let rows = self
            .engine
            .select_all("SELECT version FROM _inkhaven_schema WHERE singleton = 1")?;
        let existing = rows.into_iter().next().and_then(|r| r.into_iter().next());
        let on_disk = match existing {
            Some(DuckValue::BigInt(v)) => Some(v),
            Some(DuckValue::Int(v)) => Some(v as i64),
            Some(DuckValue::HugeInt(v)) => Some(v as i64),
            _ => None,
        };
        match on_disk {
            Some(v) if v > current => Err(anyhow!(
                "project store schema is v{v}, but this inkhaven only supports v{current} — \
                 upgrade inkhaven to open this project"
            )),
            Some(_) => Ok(()), // v <= current: nothing to migrate yet
            None => self.engine.execute_with(
                "INSERT INTO _inkhaven_schema (singleton, version) VALUES (1, ?) \
                 ON CONFLICT (singleton) DO UPDATE SET version = excluded.version",
                &[&current],
            ),
        }
    }

    pub fn add_json_with_id(&self, id: Uuid, document: JsonValue) -> Result<()> {
        let ts = now_unix_secs();
        let id_str = id.to_string();
        let doc_str = serde_json::to_string(&document)
            .map_err(|e| anyhow!("JSON serialisation failed: {e}"))?;
        let key: &str = &self.default_key;
        self.engine.execute_with(
            "INSERT INTO json_docs (id, created_at, updated_at, key, document) \
             VALUES (?, ?, ?, ?, CAST(? AS JSON))",
            &[&id_str, &ts, &ts, &key, &doc_str],
        )
    }

    pub fn get_json(&self, id: Uuid) -> Result<Option<JsonValue>> {
        let id_str = id.to_string();
        let rows = self.engine.select_all_with(
            "SELECT document FROM json_docs WHERE id = ?",
            &[&id_str],
        )?;
        match rows.into_iter().next() {
            None => Ok(None),
            Some(row) => {
                let v = row
                    .into_iter()
                    .next()
                    .ok_or_else(|| anyhow!("json_docs row missing document column"))?;
                let text = match v {
                    DuckValue::Text(s) => s,
                    DuckValue::Null => return Ok(None),
                    other => {
                        return Err(anyhow!(
                            "unexpected json document column type: {other:?}"
                        ))
                    }
                };
                let val = serde_json::from_str(&text)
                    .map_err(|e| anyhow!("JSON parse failed: {e}"))?;
                Ok(Some(val))
            }
        }
    }

    pub fn update_json(&self, id: Uuid, document: JsonValue) -> Result<()> {
        let ts = now_unix_secs();
        let id_str = id.to_string();
        let doc_str = serde_json::to_string(&document)
            .map_err(|e| anyhow!("JSON serialisation failed: {e}"))?;
        let key: &str = &self.default_key;
        self.engine.execute_with(
            "UPDATE json_docs \
             SET document = CAST(? AS JSON), key = ?, updated_at = ? \
             WHERE id = ?",
            &[&doc_str, &key, &ts, &id_str],
        )
    }

    pub fn drop_json(&self, id: Uuid) -> Result<()> {
        let id_str = id.to_string();
        self.engine
            .execute_with("DELETE FROM json_docs WHERE id = ?", &[&id_str])
    }

    /// 3.18 LI-1 — count the documents whose top-level string field
    /// `field` equals `value`, evaluated inside DuckDB. Used by the
    /// scripting layer to ask "does this project hold any Script
    /// node?" without `list_all` + a Rust-side JSON parse of every
    /// row (the hierarchy load it replaces on the hook path).
    pub fn count_by_field(&self, field: &str, value: &str) -> Result<usize> {
        let path = format!("$.{field}");
        let rows = self.engine.select_all_with(
            "SELECT COUNT(*) FROM json_docs WHERE json_extract_string(document, ?) = ?",
            &[&path, &value],
        )?;
        match rows.into_iter().next().and_then(|r| r.into_iter().next()) {
            Some(DuckValue::BigInt(n)) => Ok(n.max(0) as usize),
            Some(DuckValue::HugeInt(n)) => Ok(n.max(0) as usize),
            Some(DuckValue::Int(n)) => Ok(n.max(0) as usize),
            other => Err(anyhow!("count_by_field: unexpected COUNT value {other:?}")),
        }
    }

    pub fn list_all(&self) -> Result<Vec<(Uuid, JsonValue)>> {
        let rows = self
            .engine
            .select_all("SELECT id, document FROM json_docs")?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut cols = row.into_iter();
            let id_str = match cols.next() {
                Some(DuckValue::Text(s)) => s,
                Some(other) => {
                    return Err(anyhow!(
                        "json_docs row id column unexpected type: {other:?}"
                    ))
                }
                None => return Err(anyhow!("json_docs row missing id")),
            };
            let doc_str = match cols.next() {
                Some(DuckValue::Text(s)) => s,
                Some(other) => {
                    return Err(anyhow!(
                        "json_docs row document column unexpected type: {other:?}"
                    ))
                }
                None => return Err(anyhow!("json_docs row missing document")),
            };
            let id = Uuid::parse_str(&id_str)
                .map_err(|e| anyhow!("invalid UUID in json_docs: {e}"))?;
            let doc: JsonValue = serde_json::from_str(&doc_str)
                .map_err(|e| anyhow!("JSON parse failed: {e}"))?;
            out.push((id, doc));
        }
        Ok(out)
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.engine.checkpoint()
    }

    /// 1.2.16+ Phase P.4 — DuckDB integrity check
    /// delegated to the underlying engine.
    pub fn integrity_check(&self) -> Result<String> {
        self.engine.integrity_check()
    }
}

// ── helpers ──────────────────────────────────────────────────────────

fn now_unix_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    /// Offline DuckDB: the JSON column type works with no download, `json` is
    /// statically linked, auto-install / auto-load are off, and a query that
    /// would need an unlinked extension fails at once instead of fetching it.
    #[test]
    fn duckdb_is_embedded_and_never_fetches_extensions() {
        let dir = TempDir::new().unwrap();
        let e = StorageEngine::new(
            dir.path().join("offline.db"),
            "CREATE TABLE IF NOT EXISTS d (id INTEGER, doc JSON NOT NULL);",
            2,
        )
        .unwrap();
        e.transaction(|c| {
            c.execute("INSERT INTO d VALUES (1, CAST(? AS JSON))", ["{\"to\": \"done\"}"])?;
            let to: String = c.query_row("SELECT json_extract_string(doc, '$.to') FROM d", [], |r| r.get(0))?;
            assert_eq!(to, "done");
            for ext in LINKED_EXTENSIONS {
                let (loaded, mode): (bool, String) = c.query_row(
                    "SELECT loaded, coalesce(install_mode, '') FROM duckdb_extensions() WHERE extension_name = ?",
                    [ext],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                assert!(loaded, "{ext} must be loaded");
                assert_eq!(mode, "STATICALLY_LINKED", "{ext} must be compiled in, not installed");
            }
            for setting in ["autoinstall_known_extensions", "autoload_known_extensions", "allow_community_extensions"] {
                let v: bool = c.query_row(&format!("SELECT current_setting('{setting}')"), [], |r| r.get(0))?;
                assert!(!v, "{setting} must be off");
            }
            Ok(())
        })
        .unwrap();
        // parquet is not linked: the query must fail, not download it.
        let started = std::time::Instant::now();
        let err = e.select_all_with("SELECT * FROM read_parquet('nope.parquet')", &[]).unwrap_err().to_string();
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "no network wait: {err}");
        assert!(!err.to_lowercase().contains("http"), "{err}");
    }

    // 1.8.23 hardening — `transaction` commits on Ok and rolls back on Err, so a
    // DELETE-then-INSERT sequence that fails partway leaves no half-state.
    #[test]
    fn transaction_commits_and_rolls_back() {
        let dir = TempDir::new().unwrap();
        let e = StorageEngine::new(
            dir.path().join("tx.db"),
            "CREATE TABLE IF NOT EXISTS t (id BIGINT);",
            2,
        )
        .unwrap();
        let count = |e: &StorageEngine| -> i64 {
            let rows = e.select_all("SELECT COUNT(*) FROM t").unwrap();
            match rows[0].first() {
                Some(DuckValue::BigInt(i)) => *i,
                Some(DuckValue::Int(i)) => *i as i64,
                other => panic!("unexpected count value: {other:?}"),
            }
        };

        // Commit path: both inserts land.
        e.transaction(|c| {
            c.execute("INSERT INTO t VALUES (1)", [])?;
            c.execute("INSERT INTO t VALUES (2)", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(count(&e), 2);

        // Rollback path: an error after an insert undoes it — no half-state.
        let r: Result<()> = e.transaction(|c| {
            c.execute("INSERT INTO t VALUES (3)", [])?;
            anyhow::bail!("boom");
        });
        assert!(r.is_err());
        assert_eq!(count(&e), 2, "the failed insert must have rolled back");
    }

    /// 1.2.23 SQL hardening — the JSON store binds parameters instead of
    /// string-interpolating, so content with single quotes, double
    /// quotes, and backslashes round-trips intact (the old
    /// quote-doubling `sql_escape` didn't touch backslashes).
    #[test]
    fn json_store_roundtrips_adversarial_content() {
        let dir = TempDir::new().unwrap();
        let store = JsonStorage::new(&dir.path().join("meta.db"), 2, "doc").unwrap();
        let id = Uuid::now_v7();
        let doc = json!({
            "title": "O'Brien's \"tale\" — back\\slash and a ' quote",
            "note": "'; DROP TABLE json_docs; --",
            "path": "C:\\Users\\x\\é.txt",
        });
        store.add_json_with_id(id, doc.clone()).unwrap();
        assert_eq!(store.get_json(id).unwrap(), Some(doc.clone()));

        let updated = json!({ "title": "still O'Brien's", "n": 2 });
        store.update_json(id, updated.clone()).unwrap();
        assert_eq!(store.get_json(id).unwrap(), Some(updated));

        // The table is intact (the injection-looking string was data).
        assert_eq!(store.list_all().unwrap().len(), 1);
        store.drop_json(id).unwrap();
        assert_eq!(store.get_json(id).unwrap(), None);
    }

    /// 3.18 LI-1 — `count_by_field` counts inside DuckDB and binds both the
    /// JSON path and the value, so a `kind` filter is exact (no prefix match,
    /// no injection surface) and a missing field simply does not count.
    #[test]
    fn json_store_count_by_field_filters_exactly() {
        let dir = TempDir::new().unwrap();
        let store = JsonStorage::new(&dir.path().join("meta.db"), 2, "doc").unwrap();
        assert_eq!(store.count_by_field("kind", "script").unwrap(), 0);
        for (kind, title) in [
            ("script", "hooks"),
            ("script", "more hooks"),
            ("paragraph", "scripture"),
            ("scripts", "a near miss"),
        ] {
            store
                .add_json_with_id(Uuid::now_v7(), json!({ "kind": kind, "title": title }))
                .unwrap();
        }
        store
            .add_json_with_id(Uuid::now_v7(), json!({ "title": "no kind field" }))
            .unwrap();
        assert_eq!(store.count_by_field("kind", "script").unwrap(), 2);
        assert_eq!(store.count_by_field("kind", "paragraph").unwrap(), 1);
        assert_eq!(store.count_by_field("kind", "' OR 1=1 --").unwrap(), 0);
        assert_eq!(store.count_by_field("title", "no kind field").unwrap(), 1);
    }

    /// 3.18 LI-2 — `get_blobs` returns every stored id in one map, skips the
    /// ids that have no blob, and handles more ids than one chunk holds.
    #[test]
    fn blob_store_get_blobs_batches_and_skips_missing() {
        let dir = TempDir::new().unwrap();
        let store = BlobStorage::new(dir.path().join("blobs.db"), 2).unwrap();
        let ids: Vec<Uuid> = (0..300).map(|_| Uuid::now_v7()).collect();
        for (i, id) in ids.iter().enumerate() {
            store.add_blob_with_key(*id, format!("blob {i}").as_bytes()).unwrap();
        }
        let missing = Uuid::now_v7();
        let mut query = ids.clone();
        query.push(missing);
        let got = store.get_blobs(&query).unwrap();
        assert_eq!(got.len(), 300);
        assert_eq!(got[&ids[0]], b"blob 0");
        assert_eq!(got[&ids[299]], b"blob 299");
        assert!(!got.contains_key(&missing));
        assert!(store.get_blobs(&[]).unwrap().is_empty());
    }

    /// `App::shutdown_flush` calls `Store::checkpoint()`, which fans out to
    /// `JsonStorage::checkpoint()` + `BlobStorage::checkpoint()`. Verify
    /// both checkpoint paths drain a fresh write into the main DB file —
    /// i.e. no `.wal` should remain after checkpoint + drop.
    #[test]
    fn checkpoint_drains_wal_after_write() {
        let dir = TempDir::new().unwrap();

        // JSON path
        let json_path = dir.path().join("meta.db");
        {
            let store = JsonStorage::new(&json_path, 2, "doc").unwrap();
            let id = Uuid::now_v7();
            store
                .add_json_with_id(id, json!({"hello": "world"}))
                .unwrap();
            store.checkpoint().unwrap();
        }
        assert!(json_path.exists(), "main JSON file should exist");
        let wal = json_path.with_extension("db.wal");
        assert!(
            !wal.exists() || std::fs::metadata(&wal).unwrap().len() == 0,
            "WAL should be drained after checkpoint, found {} bytes",
            std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0)
        );

        // Blob path
        let blob_path = dir.path().join("blobs.db");
        {
            let store = BlobStorage::new(&blob_path, 2).unwrap();
            let id = Uuid::now_v7();
            store.add_blob_with_key(id, b"some bytes").unwrap();
            store.checkpoint().unwrap();
        }
        assert!(blob_path.exists());
        let wal = blob_path.with_extension("db.wal");
        assert!(
            !wal.exists() || std::fs::metadata(&wal).unwrap().len() == 0,
            "blob WAL should be drained after checkpoint",
        );
    }

    /// `App::shutdown_flush` doesn't error when nothing has been written —
    /// CHECKPOINT against an empty WAL is a no-op in DuckDB, but we want
    /// to be sure our wrapper doesn't choke.
    #[test]
    fn checkpoint_is_safe_on_empty_store() {
        let dir = TempDir::new().unwrap();
        let store = JsonStorage::new(dir.path().join("empty.db"), 2, "doc").unwrap();
        store.checkpoint().unwrap();
        store.checkpoint().unwrap(); // idempotent
    }

    /// `integrity_check` must return `"ok"` on a healthy store (and actually run
    /// — DuckDB has no `PRAGMA integrity_check`, so the old implementation
    /// errored on every call, which this test would have caught). A populated
    /// store scans clean.
    #[test]
    fn integrity_check_is_ok_on_a_healthy_store() {
        let dir = TempDir::new().unwrap();
        let store = JsonStorage::new(dir.path().join("meta.db"), 2, "doc").unwrap();
        for _ in 0..5 {
            store.add_json_with_id(Uuid::now_v7(), json!({"k": "v"})).unwrap();
        }
        assert_eq!(store.integrity_check().unwrap(), "ok");
        // An empty store is also healthy.
        let blob = BlobStorage::new(dir.path().join("blobs.db"), 2).unwrap();
        assert_eq!(blob.integrity_check().unwrap(), "ok");
    }

    /// Write-then-checkpoint-then-reopen round-trip — confirms data
    /// survives the explicit checkpoint exactly like it survives the
    /// pool-drop auto-checkpoint.
    #[test]
    fn data_survives_checkpoint_and_reopen() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("rt.db");
        let id = Uuid::now_v7();

        {
            let s = JsonStorage::new(&path, 2, "doc").unwrap();
            s.add_json_with_id(id, json!({"key": "value-1"})).unwrap();
            s.checkpoint().unwrap();
        }
        let s2 = JsonStorage::new(&path, 2, "doc").unwrap();
        let got = s2.get_json(id).unwrap();
        assert_eq!(got, Some(json!({"key": "value-1"})));
    }
}
