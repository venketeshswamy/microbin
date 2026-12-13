use std::io;
use std::path::{Path, PathBuf};

use bytesize::ByteSize;
use rusqlite::{params, Connection};

use crate::args::ARGS;
use crate::note::{Note, NoteFile};

fn sqlite_path_in(data_dir: &str) -> PathBuf {
    Path::new(data_dir).join("database.sqlite")
}

fn open_connection(data_dir: &str) -> io::Result<Connection> {
    let db_path = sqlite_path_in(data_dir);
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(&db_path)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, format!("SQLite open error: {}", e)))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    ensure_schema(&conn)?;
    Ok(conn)
}

fn map_sqlite_err(err: rusqlite::Error) -> io::Error {
    io::Error::new(io::ErrorKind::Other, format!("SQLite error: {}", err))
}

fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        params![table],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn ensure_schema(conn: &Connection) -> io::Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS notes (
            id INTEGER PRIMARY KEY,
            content TEXT NOT NULL,
            file_name TEXT,
            file_size INTEGER,
            extension TEXT NOT NULL,
            read_only INTEGER NOT NULL,
            private INTEGER NOT NULL,
            editable INTEGER NOT NULL,
            encrypt_server INTEGER NOT NULL,
            encrypt_client INTEGER NOT NULL,
            encrypted_key TEXT,
            created INTEGER NOT NULL,
            expiration INTEGER NOT NULL,
            last_read INTEGER NOT NULL,
            read_count INTEGER NOT NULL,
            burn_after_reads INTEGER NOT NULL,
            attachments TEXT,
            note_type TEXT NOT NULL,
            custom_slug TEXT UNIQUE
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_notes_custom_slug
            ON notes(custom_slug) WHERE custom_slug IS NOT NULL;
        ",
    )
    .map_err(map_sqlite_err)?;

    // Safe column migrations for older `notes` tables
    let _ = conn.execute("ALTER TABLE notes ADD COLUMN attachments TEXT", params![]);
    let _ = conn.execute("ALTER TABLE notes ADD COLUMN custom_slug TEXT", params![]);

    // Automatic one-time migration from legacy `pasta` table into `notes`
    let has_legacy = table_exists(conn, "pasta").map_err(map_sqlite_err)?;
    if has_legacy {
        let notes_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM notes", params![], |row| row.get(0))
            .map_err(map_sqlite_err)?;
        if notes_count == 0 {
            log::info!("Migrating legacy SQLite `pasta` table into `notes`...");
            let legacy_has_attachments: bool = conn
                .prepare("PRAGMA table_info(pasta)")
                .map_err(map_sqlite_err)?
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(map_sqlite_err)?
                .flatten()
                .any(|col| col == "attachments");

            let legacy_has_slug: bool = conn
                .prepare("PRAGMA table_info(pasta)")
                .map_err(map_sqlite_err)?
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(map_sqlite_err)?
                .flatten()
                .any(|col| col == "custom_slug");

            let attachments_expr = if legacy_has_attachments { "attachments" } else { "NULL" };
            let slug_expr = if legacy_has_slug { "custom_slug" } else { "NULL" };

            let sql = format!(
                "INSERT OR IGNORE INTO notes (
                    id, content, file_name, file_size, extension, read_only, private,
                    editable, encrypt_server, encrypt_client, encrypted_key, created,
                    expiration, last_read, read_count, burn_after_reads, attachments,
                    note_type, custom_slug
                )
                SELECT
                    id, content, file_name, file_size, extension, read_only, private,
                    editable, encrypt_server, encrypt_client, encrypted_key, created,
                    expiration, last_read, read_count, burn_after_reads, {attachments_expr},
                    pasta_type, {slug_expr}
                FROM pasta;"
            );
            conn.execute_batch(&sql).map_err(map_sqlite_err)?;
            log::info!("Legacy `pasta` table migration complete.");
        }
    }

    Ok(())
}

pub fn read_all() -> Vec<Note> {
    select_all_from_dir(&ARGS.data_dir).expect("Failed to load notes from SQLite database")
}

pub fn insert(note: &Note) -> io::Result<()> {
    insert_in_dir(&ARGS.data_dir, note)
}

pub fn update(note: &Note) -> io::Result<()> {
    update_in_dir(&ARGS.data_dir, note)
}

pub fn replace_all(notes: &[Note]) -> io::Result<()> {
    replace_all_in_dir(&ARGS.data_dir, notes)
}

pub fn delete_by_id(id: u64) -> io::Result<()> {
    delete_by_id_in_dir(&ARGS.data_dir, id)
}

pub fn select_all_from_dir(data_dir: &str) -> io::Result<Vec<Note>> {
    let conn = open_connection(data_dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT
                id, content, file_name, file_size, extension, read_only, private,
                editable, encrypt_server, encrypt_client, encrypted_key, created,
                expiration, last_read, read_count, burn_after_reads, note_type,
                attachments, custom_slug
             FROM notes
             ORDER BY created ASC",
        )
        .map_err(map_sqlite_err)?;

    let iter = stmt
        .query_map([], |row| {
            let file_name: Option<String> = row.get(2)?;
            let file_size: Option<u64> = row.get(3)?;
            let file = match (file_name, file_size) {
                (Some(name), Some(size)) if !name.is_empty() && size != 0 => Some(NoteFile {
                    name,
                    size: ByteSize::b(size),
                }),
                _ => None,
            };

            let attachments_json: Option<String> = row.get(17)?;
            let attachments = attachments_json
                .and_then(|json| {
                    if json.is_empty() {
                        None
                    } else {
                        serde_json::from_str::<Option<Vec<NoteFile>>>(&json).unwrap_or(None)
                    }
                });

            let custom_slug: Option<String> = row
                .get::<_, Option<String>>(18)?
                .filter(|s| !s.trim().is_empty());

            Ok(Note {
                id: row.get(0)?,
                content: row.get(1)?,
                file,
                extension: row.get(4)?,
                readonly: row.get(5)?,
                private: row.get(6)?,
                editable: row.get(7)?,
                encrypt_server: row.get(8)?,
                encrypt_client: row.get(9)?,
                encrypted_key: row.get(10)?,
                created: row.get(11)?,
                expiration: row.get(12)?,
                last_read: row.get(13)?,
                read_count: row.get(14)?,
                burn_after_reads: row.get(15)?,
                note_type: row.get(16)?,
                attachments,
                custom_slug,
            })
        })
        .map_err(map_sqlite_err)?;

    let mut notes = Vec::new();
    for item in iter {
        notes.push(item.map_err(map_sqlite_err)?);
    }
    Ok(notes)
}

pub fn insert_in_dir(data_dir: &str, note: &Note) -> io::Result<()> {
    let conn = open_connection(data_dir)?;
    conn.execute(
        "INSERT INTO notes (
            id, content, file_name, file_size, extension, read_only, private,
            editable, encrypt_server, encrypt_client, encrypted_key, created,
            expiration, last_read, read_count, burn_after_reads, note_type,
            attachments, custom_slug
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
        params![
            note.id,
            note.content,
            note.file.as_ref().map_or("", |f| f.name.as_str()),
            note.file.as_ref().map_or(0, |f| f.size.as_u64()),
            note.extension,
            note.readonly as i32,
            note.private as i32,
            note.editable as i32,
            note.encrypt_server as i32,
            note.encrypt_client as i32,
            note.encrypted_key.as_deref(),
            note.created,
            note.expiration,
            note.last_read,
            note.read_count,
            note.burn_after_reads,
            note.note_type,
            serde_json::to_string(&note.attachments).unwrap_or_default(),
            note.custom_slug.as_deref(),
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(())
}

pub fn update_in_dir(data_dir: &str, note: &Note) -> io::Result<()> {
    let conn = open_connection(data_dir)?;
    conn.execute(
        "UPDATE notes SET
            content = ?2,
            file_name = ?3,
            file_size = ?4,
            extension = ?5,
            read_only = ?6,
            private = ?7,
            editable = ?8,
            encrypt_server = ?9,
            encrypt_client = ?10,
            encrypted_key = ?11,
            created = ?12,
            expiration = ?13,
            last_read = ?14,
            read_count = ?15,
            burn_after_reads = ?16,
            note_type = ?17,
            attachments = ?18,
            custom_slug = ?19
        WHERE id = ?1",
        params![
            note.id,
            note.content,
            note.file.as_ref().map_or("", |f| f.name.as_str()),
            note.file.as_ref().map_or(0, |f| f.size.as_u64()),
            note.extension,
            note.readonly as i32,
            note.private as i32,
            note.editable as i32,
            note.encrypt_server as i32,
            note.encrypt_client as i32,
            note.encrypted_key.as_deref(),
            note.created,
            note.expiration,
            note.last_read,
            note.read_count,
            note.burn_after_reads,
            note.note_type,
            serde_json::to_string(&note.attachments).unwrap_or_default(),
            note.custom_slug.as_deref(),
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(())
}

/// Atomically replaces all notes inside a single transaction (no DROP TABLE).
pub fn replace_all_in_dir(data_dir: &str, notes: &[Note]) -> io::Result<()> {
    let mut conn = open_connection(data_dir)?;
    let tx = conn.transaction().map_err(map_sqlite_err)?;

    tx.execute("DELETE FROM notes", params![])
        .map_err(map_sqlite_err)?;

    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO notes (
                    id, content, file_name, file_size, extension, read_only, private,
                    editable, encrypt_server, encrypt_client, encrypted_key, created,
                    expiration, last_read, read_count, burn_after_reads, note_type,
                    attachments, custom_slug
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            )
            .map_err(map_sqlite_err)?;

        for note in notes {
            stmt.execute(params![
                note.id,
                note.content,
                note.file.as_ref().map_or("", |f| f.name.as_str()),
                note.file.as_ref().map_or(0, |f| f.size.as_u64()),
                note.extension,
                note.readonly as i32,
                note.private as i32,
                note.editable as i32,
                note.encrypt_server as i32,
                note.encrypt_client as i32,
                note.encrypted_key.as_deref(),
                note.created,
                note.expiration,
                note.last_read,
                note.read_count,
                note.burn_after_reads,
                note.note_type,
                serde_json::to_string(&note.attachments).unwrap_or_default(),
                note.custom_slug.as_deref(),
            ])
            .map_err(map_sqlite_err)?;
        }
    }

    tx.commit().map_err(map_sqlite_err)?;
    Ok(())
}

pub fn delete_by_id_in_dir(data_dir: &str, id: u64) -> io::Result<()> {
    let conn = open_connection(data_dir)?;
    conn.execute("DELETE FROM notes WHERE id = ?1", params![id])
        .map_err(map_sqlite_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_note(id: u64, slug: Option<&str>) -> Note {
        Note {
            id,
            content: "sqlite note".to_string(),
            file: None,
            attachments: None,
            custom_slug: slug.map(|s| s.to_string()),
            extension: "none".to_string(),
            private: false,
            readonly: false,
            editable: true,
            encrypt_server: false,
            encrypt_client: false,
            encrypted_key: None,
            created: 1000,
            expiration: 0,
            last_read: 1000,
            read_count: 1,
            burn_after_reads: 0,
            note_type: "text".to_string(),
        }
    }

    #[test]
    fn test_sqlite_persists_custom_slug() {
        let dir = TempDir::new().unwrap();
        let data_dir = dir.path().to_str().unwrap();

        let note = make_note(42, Some("my-custom-slug"));
        insert_in_dir(data_dir, &note).unwrap();

        let loaded = select_all_from_dir(data_dir).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].custom_slug.as_deref(), Some("my-custom-slug"));

        let mut updated = loaded[0].clone();
        updated.custom_slug = Some("renamed-slug".to_string());
        update_in_dir(data_dir, &updated).unwrap();

        let reloaded = select_all_from_dir(data_dir).unwrap();
        assert_eq!(reloaded[0].custom_slug.as_deref(), Some("renamed-slug"));

        replace_all_in_dir(data_dir, &reloaded).unwrap();
        let after_replace = select_all_from_dir(data_dir).unwrap();
        assert_eq!(after_replace.len(), 1);
        assert_eq!(after_replace[0].custom_slug.as_deref(), Some("renamed-slug"));
    }

    #[test]
    fn test_migrates_legacy_pasta_table() {
        let dir = TempDir::new().unwrap();
        let data_dir = dir.path().to_str().unwrap();
        let db_path = sqlite_path_in(data_dir);

        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE pasta (
                id INTEGER PRIMARY KEY,
                content TEXT NOT NULL,
                file_name TEXT,
                file_size INTEGER,
                extension TEXT NOT NULL,
                read_only INTEGER NOT NULL,
                private INTEGER NOT NULL,
                editable INTEGER NOT NULL,
                encrypt_server INTEGER NOT NULL,
                encrypt_client INTEGER NOT NULL,
                encrypted_key TEXT,
                created INTEGER NOT NULL,
                expiration INTEGER NOT NULL,
                last_read INTEGER NOT NULL,
                read_count INTEGER NOT NULL,
                burn_after_reads INTEGER NOT NULL,
                attachments TEXT,
                pasta_type TEXT NOT NULL
            );
            INSERT INTO pasta VALUES (
                7, 'legacy text', '', 0, 'none', 0, 0, 1, 0, 0, '', 100, 0, 100, 2, 0, 'null', 'text'
            );",
        )
        .unwrap();
        drop(conn);

        let migrated = select_all_from_dir(data_dir).unwrap();
        assert_eq!(migrated.len(), 1);
        assert_eq!(migrated[0].id, 7);
        assert_eq!(migrated[0].content, "legacy text");
        assert_eq!(migrated[0].note_type, "text");
        assert_eq!(migrated[0].custom_slug, None);
    }
}
