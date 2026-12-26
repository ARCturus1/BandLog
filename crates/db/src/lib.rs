//! BandLog DB: rusqlite + refinery migrations + repositories.
//! Native side only (the wasm view reaches it through IPC commands).

use std::path::Path;

use rusqlite::Connection;

pub mod repo;
pub mod util;

// Migrations from crates/db/migrations are compiled into the `migrations` module.
refinery::embed_migrations!("migrations");

#[derive(thiserror::Error, Debug)]
pub enum DbError {
    #[error("sqlite: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("миграция: {0}")]
    Migration(String),
    #[error(transparent)]
    Core(#[from] bandlog_core::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, DbError>;

pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open (or create) the DB and run migrations.
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)?;
        configure_pragmas(&conn)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// In-memory DB — for tests.
    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        configure_pragmas(&conn)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// rusqlite disables FK by default — without this ON DELETE CASCADE
/// does not work in the schema (orphan sets after discard_workout).
///
/// Also set here are the settings affecting durability and write throughput
/// (relevant for Android, where the process is killed without warning):
/// - `journal_mode = WAL` — readers do not block the writer. On an in-memory DB
///   SQLite returns `memory` and silently ignores it, which is what we want.
/// - `synchronous = NORMAL` — with WAL this is safe (data is not lost on a
///   process crash, only on power loss) and noticeably faster.
/// - `busy_timeout` — wait for the lock instead of failing with SQLITE_BUSY.
fn configure_pragmas(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;\
         PRAGMA journal_mode = WAL;\
         PRAGMA synchronous = NORMAL;\
         PRAGMA busy_timeout = 5000;",
    )?;
    Ok(())
}

/// Run the compiled-in migrations.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    migrations::runner()
        .run(conn)
        .map_err(|e| DbError::Migration(e.to_string()))?;
    // Seed the built-in trainer shapes (idempotent: a user-edited shape is
    // never overwritten).
    repo::shapes::seed_trainer_shapes(conn)?;
    Ok(())
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
