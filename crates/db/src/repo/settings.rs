//! Настройки приложения (key-value). Пока это режим камеры тренера
//! («camera_facing» → «front»/«back»).

use rusqlite::{Connection, OptionalExtension};

use crate::Result;

/// Прочитать настройку по ключу (None — не задана).
pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    let row = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .optional()?;
    Ok(row)
}

/// Записать (upsert) настройку.
pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, value),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_missing_is_none() {
        let db = crate::Database::open_in_memory().unwrap();
        assert!(get_setting(db.conn(), "nope").unwrap().is_none());
    }

    #[test]
    fn set_then_get_roundtrip_and_upsert() {
        let db = crate::Database::open_in_memory().unwrap();
        set_setting(db.conn(), "camera_facing", "back").unwrap();
        assert_eq!(
            get_setting(db.conn(), "camera_facing").unwrap().as_deref(),
            Some("back")
        );
        set_setting(db.conn(), "camera_facing", "front").unwrap();
        assert_eq!(
            get_setting(db.conn(), "camera_facing").unwrap().as_deref(),
            Some("front")
        );
    }
}
