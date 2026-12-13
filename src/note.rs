use bytesize::ByteSize;
use chrono::{Datelike, Local, TimeZone, Timelike};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::args::ARGS;
use crate::util::animalnumbers::{to_animal_names, to_u64};
use crate::util::hashids::{to_hashids, to_u64 as hashid_to_u64};
use crate::util::syntaxhighlighter::html_highlight;

pub const RESERVED_SLUGS: &[&str] = &[
    "admin",
    "api",
    "archive",
    "auth",
    "auth_admin",
    "auth_edit_private",
    "auth_file",
    "auth_raw",
    "auth_remove_private",
    "delete",
    "edit",
    "file",
    "guide",
    "list",
    "login",
    "logout",
    "n",
    "new",
    "note",
    "p",
    "qr",
    "raw",
    "remove",
    "secure_file",
    "static",
    "submit_edit_private",
    "upload",
    "url",
    "zip",
];

#[derive(Serialize, Deserialize, PartialEq, Debug, Eq, Clone)]
pub struct NoteFile {
    pub name: String,
    pub size: ByteSize,
}

impl NoteFile {
    pub fn from_unsanitized(path: &str) -> Result<Self, &'static str> {
        let path = Path::new(path);
        let name = path.file_name().ok_or("Path did not contain a file name")?;
        let name = name.to_string_lossy().replace(' ', "_");
        if name.is_empty() || name == "." || name == ".." {
            return Err("Invalid file name");
        }
        Ok(Self {
            name,
            size: ByteSize::b(0),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn url_encoded_name(&self) -> String {
        utf8_percent_encode(&self.name, NON_ALPHANUMERIC).to_string()
    }

    pub fn display_name(&self) -> &str {
        self.name.strip_suffix(".enc").unwrap_or(&self.name)
    }

    pub fn is_image(&self) -> bool {
        let lowercase_name = self.name.to_lowercase();
        let extensions = [
            ".jpg", ".jpeg", ".png", ".gif", ".bmp", ".webp", ".ico", ".svg", ".tiff", ".tif",
            ".jfif", ".pjpeg", ".pjp", ".avif", ".jxl", ".heif",
        ];
        extensions.iter().any(|&ext| lowercase_name.ends_with(ext))
    }

    pub fn is_video(&self) -> bool {
        let lowercase_name = self.name.to_lowercase();
        let extensions = [
            ".mp4", ".mov", ".wmv", ".webm", ".avi", ".flv", ".mkv", ".mts",
        ];
        extensions.iter().any(|&ext| lowercase_name.ends_with(ext))
    }

    pub fn embeddable(&self) -> bool {
        self.is_image() || self.is_video()
    }

    pub fn extension(&self) -> String {
        std::path::Path::new(&self.name)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("FILE")
            .to_uppercase()
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Note {
    pub id: u64,
    pub content: String,
    pub file: Option<NoteFile>,
    #[serde(default)]
    pub attachments: Option<Vec<NoteFile>>,
    /// Optional user-defined slug. When set, the note is accessible via
    /// /note/{custom_slug} (and legacy /upload/{custom_slug}) in addition to its generated ID.
    #[serde(default)]
    pub custom_slug: Option<String>,
    pub extension: String,
    pub private: bool,
    pub readonly: bool,
    pub editable: bool,
    pub encrypt_server: bool,
    pub encrypt_client: bool,
    pub encrypted_key: Option<String>,
    pub created: i64,
    pub expiration: i64,
    pub last_read: i64,
    pub read_count: u64,
    pub burn_after_reads: u64,
    #[serde(alias = "pasta_type")]
    pub note_type: String,
}

impl Note {
    /// Validates and normalizes a user-defined custom URL slug.
    pub fn validate_custom_slug(raw: &str) -> Result<String, &'static str> {
        let slug = raw.trim().to_lowercase();
        if slug.is_empty() {
            return Err("Custom URL cannot be empty.");
        }
        if slug.len() < 2 {
            return Err("Custom URL must be at least 2 characters long.");
        }
        if slug.len() > 64 {
            return Err("Custom URL must be 64 characters or fewer.");
        }
        if !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(
                "Custom URL can only contain letters (a-z), numbers (0-9), hyphens (-), and underscores (_).",
            );
        }
        if RESERVED_SLUGS.contains(&slug.as_str()) {
            return Err("That custom URL is reserved by the app. Please choose another one.");
        }
        Ok(slug)
    }

    /// Generates a random non-zero ID with at most 3 animal names (64^3 - 1 = 262,143)
    /// that does not collide with existing notes. Falls back to a wider range if nearly full.
    pub fn generate_unique_id(existing: &[Note]) -> u64 {
        let mut rng = rand::thread_rng();
        let max_short = 262_143u64; // 64^3 - 1 -> always 2–3 animal words max
        let id_taken = |candidate: u64| {
            let animal = if ARGS.hash_ids {
                to_hashids(candidate)
            } else {
                to_animal_names(candidate)
            };
            existing.iter().any(|n| {
                n.id == candidate
                    || n.custom_slug
                        .as_deref()
                        .map(|s| s.eq_ignore_ascii_case(&animal))
                        == Some(true)
            })
        };
        for _ in 0..500 {
            let candidate = rng.gen_range(1..=max_short);
            if !id_taken(candidate) {
                return candidate;
            }
        }
        // Fallback if almost all 3-animal IDs are somehow taken (up to 4 animals: 64^4 - 1)
        let max_four = 16_777_215u64;
        loop {
            let candidate = rng.gen_range(1..=max_four);
            if !id_taken(candidate) {
                return candidate;
            }
        }
    }

    pub fn find_index(notes: &[Note], slug_or_id: &str) -> Option<usize> {
        let numeric_id = if ARGS.hash_ids {
            hashid_to_u64(slug_or_id).unwrap_or(0)
        } else {
            to_u64(slug_or_id).unwrap_or(0)
        };

        // Match by generated numeric/animal/hash ID first
        if numeric_id != 0 {
            if let Some(pos) = notes.iter().position(|n| n.id == numeric_id) {
                return Some(pos);
            }
        }

        // Fall back to custom slug (case-insensitive for friendliness)
        let lower = slug_or_id.to_lowercase();
        notes
            .iter()
            .position(|n| n.custom_slug.as_deref().map(|s| s.eq_ignore_ascii_case(&lower)) == Some(true))
    }

    /// Returns the preferred URL slug (custom slug if set, otherwise generated animal/hash ID).
    pub fn url_slug(&self) -> String {
        self.custom_slug
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.id_as_animals())
    }

    pub fn id_as_animals(&self) -> String {
        if ARGS.hash_ids {
            to_hashids(self.id)
        } else {
            to_animal_names(self.id)
        }
    }

    pub fn has_file(&self) -> bool {
        self.file.is_some()
    }

    pub fn total_size_as_string(&self) -> String {
        let mut total_size_bytes = self.content.as_bytes().len();
        if let Some(file) = &self.file {
            total_size_bytes += file.size.as_u64() as usize;
        }
        if let Some(attachments) = &self.attachments {
            for attachment in attachments {
                total_size_bytes += attachment.size.as_u64() as usize;
            }
        }

        if total_size_bytes < 1024 {
            format!("{} B", total_size_bytes)
        } else if total_size_bytes < 1024 * 1024 {
            format!("{} KB", total_size_bytes / 1024)
        } else if total_size_bytes < 1024 * 1024 * 1024 {
            format!("{} MB", total_size_bytes / (1024 * 1024))
        } else {
            format!("{} GB", total_size_bytes / (1024 * 1024 * 1024))
        }
    }

    pub fn file_embeddable(&self) -> bool {
        self.has_file()
            && self.file.as_ref().map_or(false, |f| f.embeddable())
            && !(self.encrypt_server || self.encrypt_client)
    }

    pub fn created_as_string(&self) -> String {
        Local
            .timestamp_opt(self.created, 0)
            .map(|date| {
                format!(
                    "{:02}-{:02} {:02}:{:02}",
                    date.month(),
                    date.day(),
                    date.hour(),
                    date.minute(),
                )
            })
            .earliest()
            .unwrap_or_else(|| {
                log::error!("Failed to process created date");
                String::from("Unknown")
            })
    }

    pub fn expiration_as_string(&self) -> String {
        if self.expiration == 0 {
            String::from("Never")
        } else {
            Local
                .timestamp_opt(self.expiration, 0)
                .map(|date| {
                    format!(
                        "{:02}-{:02} {:02}:{:02}",
                        date.month(),
                        date.day(),
                        date.hour(),
                        date.minute(),
                    )
                })
                .earliest()
                .unwrap_or_else(|| {
                    log::error!("Failed to process expiration");
                    String::from("Never")
                })
        }
    }

    pub fn last_read_time_ago_as_string(&self) -> String {
        let timenow = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|n| n.as_secs() as i64)
            .unwrap_or(0);

        let elapsed = (timenow - self.last_read).max(0);
        let days = elapsed / 86400;
        if days > 1 {
            return format!("{} days ago", days);
        }
        let hours = elapsed / 3600;
        if hours > 1 {
            return format!("{} hours ago", hours);
        }
        let minutes = elapsed / 60;
        if minutes > 1 {
            return format!("{} minutes ago", minutes);
        }
        if elapsed > 1 {
            return format!("{} seconds ago", elapsed);
        }
        String::from("just now")
    }

    pub fn short_last_read_time_ago_as_string(&self) -> String {
        let timenow = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|n| n.as_secs() as i64)
            .unwrap_or(0);

        let elapsed = (timenow - self.last_read).max(0);
        let days = elapsed / 86400;
        if days > 1 {
            return format!("{} d ago", days);
        }
        let hours = elapsed / 3600;
        if hours > 1 {
            return format!("{} h ago", hours);
        }
        let minutes = elapsed / 60;
        if minutes > 1 {
            return format!("{} m ago", minutes);
        }
        if elapsed > 1 {
            return format!("{} s ago", elapsed);
        }
        String::from("just now")
    }

    pub fn last_read_days_ago(&self) -> u16 {
        let timenow = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|n| n.as_secs() as i64)
            .unwrap_or(0);

        ((timenow - self.last_read).max(0) / 86400) as u16
    }

    pub fn content_syntax_highlighted(&self) -> String {
        html_highlight(&self.content, &self.extension)
    }

    pub fn content_not_highlighted(&self) -> String {
        html_highlight(&self.content, "txt")
    }

    pub fn content_escaped(&self) -> String {
        html_escape::encode_text(
            &self
                .content
                .replace('\\', "\\\\")
                .replace('`', "\\`")
                .replace('$', "\\$"),
        )
        .to_string()
    }

    pub fn content_textarea_safe(&self) -> String {
        html_escape::encode_text(&self.content).to_string()
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_note(id: u64, custom_slug: Option<&str>) -> Note {
        Note {
            id,
            content: "hello".to_string(),
            file: None,
            attachments: None,
            custom_slug: custom_slug.map(|s| s.to_string()),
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
    fn test_validate_custom_slug() {
        assert_eq!(Note::validate_custom_slug(" My-Note_1 ").unwrap(), "my-note_1");
        assert!(Note::validate_custom_slug("").is_err());
        assert!(Note::validate_custom_slug("a").is_err());
        assert!(Note::validate_custom_slug("bad slug").is_err());
        assert!(Note::validate_custom_slug("a/b").is_err());
        assert!(Note::validate_custom_slug("../etc").is_err());
        assert!(Note::validate_custom_slug("admin").is_err());
        assert!(Note::validate_custom_slug("list").is_err());
        assert!(Note::validate_custom_slug("note").is_err());
        assert!(Note::validate_custom_slug(&"x".repeat(65)).is_err());
    }

    #[test]
    fn test_generate_unique_id_avoids_existing() {
        let existing = vec![sample_note(42, None), sample_note(100, None)];
        let id = Note::generate_unique_id(&existing);
        assert_ne!(id, 0);
        assert_ne!(id, 42);
        assert_ne!(id, 100);
        assert!(id <= 262_143, "short ID should stay within 3 animal words");
    }

    #[test]
    fn test_serde_alias_pasta_type() {
        let legacy_json = r#"{"id":51064,"content":"https://blog.withkarthik.com","file":null,"attachments":null,"custom_slug":"blog","extension":"none","private":false,"readonly":false,"editable":true,"encrypt_server":false,"encrypt_client":false,"encrypted_key":"","created":1780497395,"expiration":1780583795,"last_read":1780500162,"read_count":2,"burn_after_reads":0,"pasta_type":"url"}"#;
        let note: Note = serde_json::from_str(legacy_json).expect("should parse legacy JSON");
        assert_eq!(note.id, 51064);
        assert_eq!(note.custom_slug.as_deref(), Some("blog"));
        assert_eq!(note.note_type, "url");
        assert_eq!(note.url_slug(), "blog");
    }

    #[test]
    fn test_find_index_by_custom_slug_case_insensitive() {
        let notes = vec![sample_note(12345, Some("my-note"))];
        assert_eq!(Note::find_index(&notes, "my-note"), Some(0));
        assert_eq!(Note::find_index(&notes, "MY-NOTE"), Some(0));
        assert_eq!(Note::find_index(&notes, "missing"), None);
    }
}
