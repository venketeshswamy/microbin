use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::args::ARGS;
use crate::note::Note;

fn database_path_in(data_dir: &str) -> PathBuf {
    Path::new(data_dir).join("database.json")
}

pub fn read_all() -> Vec<Note> {
    load_from_dir(&ARGS.data_dir).expect("Failed to load notes from JSON database")
}

pub fn save_all(notes: &[Note]) -> io::Result<()> {
    save_to_dir(&ARGS.data_dir, notes)
}

pub fn save_to_dir(data_dir: &str, notes: &[Note]) -> io::Result<()> {
    let db_path = database_path_in(data_dir);
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = db_path.with_extension("json.tmp");
    {
        let tmp_file = File::create(&tmp_path)?;
        let mut writer = BufWriter::new(tmp_file);
        serde_json::to_writer(&mut writer, notes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        writer.flush()?;
        let file = writer.into_inner()?;
        file.sync_all()?;
    }

    fs::rename(&tmp_path, &db_path)?;
    Ok(())
}

pub fn load_from_dir(data_dir: &str) -> io::Result<Vec<Note>> {
    let db_path = database_path_in(data_dir);
    if !db_path.exists() {
        log::info!(
            "JSON database {} not found — initializing empty database.",
            db_path.display()
        );
        save_to_dir(data_dir, &[])?;
        return Ok(Vec::new());
    }

    let file = File::open(&db_path)?;
    let reader = BufReader::new(file);
    match serde_json::from_reader::<_, Vec<Note>>(reader) {
        Ok(notes) => Ok(notes),
        Err(err) => {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let backup_path = db_path.with_extension(format!("json.corrupt.{}", ts));
            if let Err(copy_err) = fs::copy(&db_path, &backup_path) {
                log::error!(
                    "Failed to back up corrupt database {} to {}: {}",
                    db_path.display(),
                    backup_path.display(),
                    copy_err
                );
            } else {
                log::error!(
                    "JSON database {} is corrupt ({}). Backed up to {}. Refusing to overwrite with empty data.",
                    db_path.display(),
                    err,
                    backup_path.display()
                );
            }
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Corrupt JSON database at {} (backup saved to {}): {}",
                    db_path.display(),
                    backup_path.display(),
                    err
                ),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_note(id: u64, slug: Option<&str>) -> Note {
        Note {
            id,
            content: "test content".to_string(),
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
            read_count: 0,
            burn_after_reads: 0,
            note_type: "text".to_string(),
        }
    }

    #[test]
    fn test_round_trip_respects_custom_data_dir() {
        let dir = TempDir::new().unwrap();
        let data_dir = dir.path().to_str().unwrap();

        let loaded_empty = load_from_dir(data_dir).unwrap();
        assert!(loaded_empty.is_empty());
        assert!(dir.path().join("database.json").exists());

        let notes = vec![make_note(1, Some("hello-world"))];
        save_to_dir(data_dir, &notes).unwrap();

        let reloaded = load_from_dir(data_dir).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].custom_slug.as_deref(), Some("hello-world"));
    }

    #[test]
    fn test_corrupt_json_is_backed_up_and_not_wiped() {
        let dir = TempDir::new().unwrap();
        let data_dir = dir.path().to_str().unwrap();
        let db_path = dir.path().join("database.json");
        fs::write(&db_path, "{ not valid json").unwrap();

        let result = load_from_dir(data_dir);
        assert!(result.is_err());

        // Original corrupt file still intact
        assert_eq!(fs::read_to_string(&db_path).unwrap(), "{ not valid json");
        // A backup file was created
        let has_backup = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains("corrupt"));
        assert!(has_backup);
    }
}
