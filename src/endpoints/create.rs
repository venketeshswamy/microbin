use crate::args::{Args, ARGS};
use crate::note::{Note, NoteFile};
use crate::util::auth::constant_time_eq;
use crate::util::db::insert;
use crate::util::misc::{encrypt, encrypt_file, is_valid_url};
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::cookie::{Cookie, SameSite};
use actix_web::error::{ErrorBadRequest, ErrorInternalServerError};
use actix_web::{get, web, Error, HttpResponse, Responder};
use askama::Template;
use bytes::BytesMut;
use bytesize::ByteSize;
use futures::TryStreamExt;
use log::warn;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate<'a> {
    args: &'a Args,
    status: String,
    default_privacy_value: String,
    max_expiry_index: usize,
}

fn render_index_with_status(status: String) -> HttpResponse {
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        IndexTemplate {
            args: &ARGS,
            status,
            default_privacy_value: ARGS
                .default_privacy
                .as_ref()
                .map_or_else(|| String::from("public"), |s| s.clone()),
            max_expiry_index: ARGS.max_expiry_index(),
        }
        .render()
        .unwrap_or_else(|_| String::from("Failed to render home page.")),
    )
}

#[get("/")]
pub async fn index() -> impl Responder {
    render_index_with_status(String::new())
}

#[get("/{status}")]
pub async fn index_with_status(param: web::Path<String>) -> HttpResponse {
    render_index_with_status(param.into_inner())
}

const EXPIRATION_OPTIONS: &[&str] = &[
    "1min",
    "10min",
    "1hour",
    "24hour",
    "3days",
    "1week",
    "1month",
    "6months",
    "1year",
    "2years",
    "4years",
    "8years",
    "16years",
    "never",
];

pub fn expiration_to_timestamp(expiration: &str, timenow: i64) -> i64 {
    match expiration {
        "1min" => timenow + 60,
        "10min" => timenow + 60 * 10,
        "1hour" => timenow + 60 * 60,
        "24hour" => timenow + 60 * 60 * 24,
        "3days" => timenow + 60 * 60 * 24 * 3,
        "1week" => timenow + 60 * 60 * 24 * 7,
        "1month" => timenow + 60 * 60 * 24 * 30,
        "6months" => timenow + 60 * 60 * 24 * 30 * 6,
        "1year" => timenow + 60 * 60 * 24 * 365,
        "2years" => timenow + 60 * 60 * 24 * 365 * 2,
        "4years" => timenow + 60 * 60 * 24 * 365 * 4,
        "8years" => timenow + 60 * 60 * 24 * 365 * 8,
        "16years" => timenow + 60 * 60 * 24 * 365 * 16,
        "never" => {
            if ARGS.eternal_pasta {
                0
            } else {
                timenow + 60 * 60 * 24 * 7
            }
        }
        _ => {
            log::error!("Unexpected expiration time: {}", expiration);
            timenow + 60 * 60 * 24 * 7
        }
    }
}

pub fn is_valid_expiration(expiration: &str, max_expiry: &str) -> bool {
    let max_index = EXPIRATION_OPTIONS
        .iter()
        .position(|&x| x == max_expiry)
        .unwrap_or(5);
    let current_index = EXPIRATION_OPTIONS
        .iter()
        .position(|&x| x == expiration)
        .unwrap_or(0);
    current_index <= max_index
}

fn render_bad_request_page(message: &str) -> HttpResponse {
    HttpResponse::BadRequest()
        .content_type("text/html; charset=utf-8")
        .body(
            IndexTemplate {
                args: &ARGS,
                status: message.to_string(),
                default_privacy_value: ARGS
                    .default_privacy
                    .as_ref()
                    .map_or_else(|| String::from("public"), |s| s.clone()),
                max_expiry_index: ARGS.max_expiry_index(),
            }
            .render()
            .unwrap_or_else(|_| message.to_string()),
        )
}

pub async fn create(
    data: web::Data<AppState>,
    mut payload: Multipart,
) -> Result<HttpResponse, Error> {
    let timenow = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|n| n.as_secs() as i64)
        .unwrap_or(0);

    let mut new_note = Note {
        id: 0, // Assigned under mutex right before insert to guarantee uniqueness
        content: String::new(),
        file: None,
        extension: String::from("none"),
        private: false,
        readonly: false,
        editable: ARGS.editable,
        encrypt_server: false,
        encrypted_key: Some(String::new()),
        encrypt_client: false,
        created: timenow,
        read_count: 0,
        burn_after_reads: 0,
        last_read: timenow,
        note_type: String::from("text"),
        expiration: expiration_to_timestamp(&ARGS.default_expiry, timenow),
        attachments: None,
        custom_slug: None,
    };

    let mut random_key = String::new();
    let mut plain_key = String::new();
    let mut uploader_password = String::new();
    let mut custom_slug_raw = String::new();

    // Stage uploads in a temp directory under data_dir so validation failures never leave orphan files.
    let tmp_base = PathBuf::from(&ARGS.data_dir).join("attachments").join(".tmp");
    let mut staged_dir: Option<tempfile::TempDir> = None;

    while let Some(mut field) = payload.try_next().await? {
        let Some(field_name) = field.name() else {
            continue;
        };
        match field_name {
            "uploader_password" => {
                while let Some(chunk) = field.try_next().await? {
                    uploader_password.push_str(&String::from_utf8_lossy(&chunk));
                }
            }
            "random_key" => {
                while let Some(chunk) = field.try_next().await? {
                    random_key.push_str(&String::from_utf8_lossy(&chunk));
                }
            }
            "privacy" => {
                let mut privacy = String::new();
                while let Some(chunk) = field.try_next().await? {
                    privacy.push_str(&String::from_utf8_lossy(&chunk));
                }
                new_note.private = !matches!(privacy.as_str(), "public");
                new_note.readonly = privacy == "readonly" && ARGS.enable_readonly;
                new_note.encrypt_client = privacy == "secret";
                new_note.encrypt_server = matches!(privacy.as_str(), "private" | "secret");
            }
            "plain_key" => {
                while let Some(chunk) = field.try_next().await? {
                    plain_key.push_str(&String::from_utf8_lossy(&chunk));
                }
            }
            "encrypted_random_key" => {
                let mut buf = String::new();
                while let Some(chunk) = field.try_next().await? {
                    buf.push_str(&String::from_utf8_lossy(&chunk));
                }
                new_note.encrypted_key = Some(buf);
            }
            "expiration" => {
                let mut expiration_str = String::new();
                while let Some(chunk) = field.try_next().await? {
                    expiration_str.push_str(&String::from_utf8_lossy(&chunk));
                }
                if !is_valid_expiration(&expiration_str, &ARGS.max_expiry) {
                    return Err(ErrorBadRequest("Expiration exceeds maximum allowed"));
                }
                new_note.expiration = expiration_to_timestamp(&expiration_str, timenow);
            }
            "burn_after" => {
                let mut val = String::new();
                while let Some(chunk) = field.try_next().await? {
                    val.push_str(&String::from_utf8_lossy(&chunk));
                }
                new_note.burn_after_reads = match val.trim() {
                    "1" => 1,
                    "10" => 10,
                    "100" => 100,
                    "1000" => 1000,
                    "10000" => 10000,
                    "0" => 0,
                    other => {
                        log::error!("Unexpected burn after value: {}", other);
                        0
                    }
                };
            }
            "content" => {
                let mut buf = BytesMut::new();
                while let Some(chunk) = field.try_next().await? {
                    buf.extend_from_slice(&chunk);
                }
                if !buf.is_empty() {
                    new_note.content = String::from_utf8(buf.to_vec())
                        .map_err(|_| ErrorBadRequest("Invalid UTF-8 in content"))?;
                    new_note.note_type = if is_valid_url(&new_note.content) {
                        String::from("url")
                    } else {
                        String::from("text")
                    };
                }
            }
            "syntax_highlight" => {
                let mut ext = String::new();
                while let Some(chunk) = field.try_next().await? {
                    ext.push_str(&String::from_utf8_lossy(&chunk));
                }
                if !ext.is_empty() {
                    new_note.extension = ext;
                }
            }
            "file" => {
                if ARGS.no_file_upload {
                    continue;
                }

                let path = field.content_disposition().and_then(|cd| cd.get_filename());
                let path = match path {
                    Some("") | None => continue,
                    Some(p) => p,
                };

                let mut file = match NoteFile::from_unsanitized(path) {
                    Ok(f) => f,
                    Err(e) => {
                        warn!("Unsafe file name: {e:?}");
                        continue;
                    }
                };

                if staged_dir.is_none() {
                    std::fs::create_dir_all(&tmp_base).map_err(|e| {
                        log::error!("Failed to create temp upload dir: {}", e);
                        ErrorInternalServerError("Failed to prepare upload directory")
                    })?;
                    staged_dir = Some(tempfile::TempDir::new_in(&tmp_base).map_err(|e| {
                        log::error!("Failed to create staged temp dir: {}", e);
                        ErrorInternalServerError("Failed to prepare upload directory")
                    })?);
                }

                let filepath = staged_dir.as_ref().unwrap().path().join(file.name());
                let mut f = web::block(move || std::fs::File::create(filepath)).await??;
                let mut size = 0usize;
                let max_bytes = if new_note.encrypt_server {
                    ARGS.max_file_size_encrypted_mb * 1024 * 1024
                } else {
                    ARGS.max_file_size_unencrypted_mb * 1024 * 1024
                };

                while let Some(chunk) = field.try_next().await? {
                    size += chunk.len();
                    if size > max_bytes {
                        return Ok(render_bad_request_page("File exceeded maximum allowed size."));
                    }
                    f = web::block(move || f.write_all(&chunk).map(|_| f)).await??;
                }

                file.size = ByteSize::b(size as u64);

                if new_note.file.is_none() {
                    new_note.file = Some(file);
                } else {
                    new_note.attachments.get_or_insert_with(Vec::new).push(file);
                }
                new_note.note_type = String::from("text");
            }
            "custom_slug" => {
                while let Some(chunk) = field.try_next().await? {
                    custom_slug_raw.push_str(&String::from_utf8_lossy(&chunk));
                }
            }
            field => {
                log::warn!("Ignoring unexpected multipart field: {}", field);
            }
        }
    }

    if ARGS.readonly {
        if let Some(expected) = ARGS.uploader_password.as_ref() {
            if !constant_time_eq(uploader_password.trim().as_bytes(), expected.trim().as_bytes()) {
                return Ok(HttpResponse::Found()
                    .append_header(("Location", format!("{}/incorrect", ARGS.public_path_as_str())))
                    .finish());
            }
        }
    }

    // Validate & normalize custom slug before creating permanent directories
    let validated_slug = if !custom_slug_raw.trim().is_empty() {
        match Note::validate_custom_slug(&custom_slug_raw) {
            Ok(slug) => Some(slug),
            Err(msg) => return Ok(render_bad_request_page(msg)),
        }
    } else {
        None
    };

    // Reserve unique ID and verify slug availability under lock
    let (id, target_dir_name) = {
        let notes = data
            .notes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(ref slug) = validated_slug {
            let slug_taken = notes.iter().any(|n| {
                n.custom_slug
                    .as_deref()
                    .map(|s| s.eq_ignore_ascii_case(slug))
                    == Some(true)
                    || n.id_as_animals().eq_ignore_ascii_case(slug)
            });
            if slug_taken {
                log::warn!("Custom URL '{}' is already taken", slug);
                return Ok(render_bad_request_page(
                    "That custom URL is already taken. Please pick another one.",
                ));
            }
        }

        let id = Note::generate_unique_id(&notes);
        new_note.id = id;
        new_note.custom_slug = validated_slug.clone();
        (id, new_note.id_as_animals())
    };

    // Move staged files to final attachments directory now that validation succeeded
    if let Some(temp_dir) = staged_dir {
        let final_dir = PathBuf::from(&ARGS.data_dir)
            .join("attachments")
            .join(&target_dir_name);
        std::fs::create_dir_all(&final_dir).map_err(|e| {
            log::error!("Failed to create final attachments dir: {}", e);
            ErrorInternalServerError("Failed to save uploaded files")
        })?;

        for entry in std::fs::read_dir(temp_dir.path())? {
            let entry = entry?;
            let dest = final_dir.join(entry.file_name());
            if let Err(rename_err) = std::fs::rename(entry.path(), &dest) {
                // Fallback copy+remove if rename fails across mount points
                log::debug!("Rename fallback to copy for {:?}: {}", dest, rename_err);
                std::fs::copy(entry.path(), &dest)?;
            }
        }
    }

    if !plain_key.is_empty() && new_note.readonly {
        new_note.encrypted_key = Some(encrypt(id.to_string().as_str(), &plain_key));
    }

    if new_note.encrypt_server && !new_note.readonly && !new_note.content.is_empty() {
        let key = if new_note.encrypt_client {
            &random_key
        } else {
            &plain_key
        };
        new_note.content = encrypt(&new_note.content, key);
    }

    if new_note.encrypt_server && !new_note.readonly {
        let mut files_to_encrypt: Vec<&NoteFile> = Vec::new();
        if let Some(file) = &new_note.file {
            files_to_encrypt.push(file);
        }
        if let Some(attachments) = &new_note.attachments {
            files_to_encrypt.extend(attachments.iter());
        }

        let key = if new_note.encrypt_client {
            &random_key
        } else {
            &plain_key
        };

        for file in files_to_encrypt {
            let filepath = format!("{}/attachments/{}/{}", ARGS.data_dir, &target_dir_name, file.name());
            encrypt_file(key, &filepath).map_err(|e| {
                log::error!("Failed to encrypt file {}: {}", filepath, e);
                ErrorInternalServerError("Failed to encrypt uploaded file")
            })?;
        }
    }

    let encrypt_server = new_note.encrypt_server;
    let slug = new_note.url_slug();

    // Persist once — no duplicate loop writes!
    {
        let mut notes = data
            .notes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        notes.push(new_note.clone());
        if let Err(e) = insert(&notes, &new_note) {
            notes.pop();
            log::error!("Failed to persist new note {}: {}", id, e);
            return Err(ErrorInternalServerError("Failed to save note to database"));
        }
    }

    if encrypt_server {
        Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!("{}/auth/{}/success", ARGS.public_path_as_str(), slug),
            ))
            .finish())
    } else {
        let expiry = (timenow as u64) + 15;
        let encoded_token = crate::util::hashids::HARSH.encode(&[expiry, id]);

        Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!("{}/note/{}", ARGS.public_path_as_str(), slug),
            ))
            .cookie(
                Cookie::build("owner_token", encoded_token)
                    .path("/")
                    .http_only(true)
                    .same_site(SameSite::Lax)
                    .max_age(actix_web::cookie::time::Duration::seconds(15))
                    .finish(),
            )
            .finish())
    }
}
