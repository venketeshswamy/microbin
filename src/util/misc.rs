use crate::args::ARGS;
use crate::note::Note;
use linkify::{LinkFinder, LinkKind};
use magic_crypt::{new_magic_crypt, MagicCryptTrait};
use qrcode_generator::QrCodeEcc;
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use super::db;

pub fn remove_expired(notes: &mut Vec<Note>) {
    let timenow = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|n| n.as_secs() as i64)
        .unwrap_or(0);

    let mut expired_ids = Vec::new();
    notes.retain(|n| {
        let keep = (n.expiration == 0 || n.expiration > timenow)
            && (n.read_count < n.burn_after_reads || n.burn_after_reads == 0)
            && (n.last_read_days_ago() < ARGS.gc_days || ARGS.gc_days == 0);

        if !keep {
            expired_ids.push(n.id);
            let dir_path = format!("{}/attachments/{}", ARGS.data_dir, n.id_as_animals());
            if fs::metadata(&dir_path).is_ok() {
                if let Err(e) = fs::remove_dir_all(&dir_path) {
                    log::error!("Failed to delete attachment directory {}: {}", dir_path, e);
                }
            }
        }
        keep
    });

    if !expired_ids.is_empty() {
        if ARGS.json_db {
            if let Err(e) = db::replace_all(notes) {
                log::error!("Failed to persist expired note cleanup: {}", e);
            }
        } else {
            for id in expired_ids {
                if let Err(e) = db::delete(notes, id) {
                    log::error!("Failed to delete expired note {}: {}", id, e);
                }
            }
        }
    }

    // Clean up orphaned attachment directories (skipping .tmp used during active uploads)
    let valid_ids: std::collections::HashSet<String> =
        notes.iter().map(|n| n.id_as_animals()).collect();

    let attachments_path = format!("{}/attachments", ARGS.data_dir);
    if let Ok(entries) = fs::read_dir(&attachments_path) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_dir() {
                    if let Some(dir_name) = entry.file_name().to_str() {
                        if dir_name == ".tmp" {
                            continue;
                        }
                        if !valid_ids.contains(dir_name) {
                            log::info!("Removing orphaned upload directory: {}", dir_name);
                            if let Err(e) = fs::remove_dir_all(entry.path()) {
                                log::error!("Failed to remove orphaned upload {}: {}", dir_name, e);
                            }
                        }
                    }
                }
            }
        }
    }
}

pub fn string_to_qr_svg(str: &str) -> String {
    qrcode_generator::to_svg_to_string(str, QrCodeEcc::Low, 256, None::<&str>)
        .unwrap_or_else(|_| String::new())
}

pub fn is_valid_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let finder = LinkFinder::new();
    let spans: Vec<_> = finder.spans(trimmed).collect();
    matches!(spans.first(), Some(span) if spans.len() == 1 && span.as_str() == trimmed && span.kind() == Some(&LinkKind::Url))
}

pub fn encrypt(text_str: &str, key_str: &str) -> String {
    if text_str.is_empty() {
        return String::from("");
    }
    let mc = new_magic_crypt!(key_str, 256);
    mc.encrypt_str_to_base64(text_str)
}

pub fn decrypt(text_str: &str, key_str: &str) -> Result<String, magic_crypt::MagicCryptError> {
    if text_str.is_empty() {
        return Ok(String::from(""));
    }
    let mc = new_magic_crypt!(key_str, 256);
    mc.decrypt_base64_to_string(text_str)
}

pub fn encrypt_file(
    passphrase: &str,
    input_file_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let file = File::open(input_file_path)?;
    let mut reader = BufReader::new(file);
    let mut input_data = Vec::new();
    reader.read_to_end(&mut input_data)?;

    let mc = new_magic_crypt!(passphrase, 256);
    let ciphertext = mc.encrypt_bytes_to_bytes(&input_data[..]);

    let mut f = File::create(format!("{}.enc", input_file_path))?;
    f.write_all(ciphertext.as_slice())?;
    fs::remove_file(input_file_path)?;

    Ok(())
}

pub fn decrypt_file(
    passphrase: &str,
    input_file: &File,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut reader = BufReader::new(input_file);
    let mut ciphertext = Vec::new();
    reader.read_to_end(&mut ciphertext)?;

    let mc = new_magic_crypt!(passphrase, 256);
    mc.decrypt_bytes_to_bytes(&ciphertext[..])
        .map_err(|_| "Failed to decrypt file".into())
}
