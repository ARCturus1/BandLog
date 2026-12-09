//! BandLog DB: rusqlite + refinery-миграции + репозитории.
//! Только нативная сторона (wasm-вью ходит сюда через IPC-команды).

use std::path::Path;

use rusqlite::Connection;

pub mod repo;
pub mod util;

// Миграции из crates/db/migrations вкомпилированы в модуль `migrations`.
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
    /// Открыть (или создать) БД и прогнать миграции.
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)?;
        enable_fk(&conn)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// БД в памяти — для тестов.
    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        enable_fk(&conn)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// rusqlite по умолчанию выключает FK — без этого ON DELETE CASCADE
/// в схеме не работает (сеты-сироты после discard_workout).
fn enable_fk(conn: &Connection) -> Result<()> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(())
}

/// Прогнать вкомпилированные миграции.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    migrations::runner()
        .run(conn)
        .map_err(|e| DbError::Migration(e.to_string()))?;
    Ok(())
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
