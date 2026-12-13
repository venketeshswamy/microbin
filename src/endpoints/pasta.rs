use crate::args::{Args, ARGS};
use crate::endpoints::errors::ErrorTemplate;
use crate::note::Note;
use crate::util::animalnumbers::to_u64;
use crate::util::auth;
use crate::util::db::update;
use crate::util::hashids::to_u64 as hashid_to_u64;
use crate::util::misc::{decrypt, remove_expired};
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::{get, post, web, Error, HttpRequest, HttpResponse};
use askama::Template;

use std::time::{SystemTime, UNIX_EPOCH};

fn not_found_response() -> HttpResponse {
    HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(
            ErrorTemplate { args: &ARGS }
                .render()
                .unwrap_or_else(|_| String::from("Not found")),
        )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|n| n.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Template)]
#[template(path = "upload.html", escape = "none")]
struct PastaTemplate<'a> {
    note: &'a Note,
    args: &'a Args,
}

fn pastaresponse(
    data: web::Data<AppState>,
    id: web::Path<String>,
    password: String,
    skip_increment: bool,
) -> HttpResponse {
    // get access to the Note collection
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    // Save the raw slug string before consuming the Path (needed for custom slug fallback)
    let slug_str = id.into_inner();

    // remove expired notes (including this one if needed)
    remove_expired(&mut notes);

    let (index, found) = match Note::find_index(&notes, &slug_str) {
        Some(idx) => (idx, true),
        None => (0, false),
    };

    if found {
        if notes[index].encrypt_server && password == *"" {
            return HttpResponse::Found()
                .append_header((
                    "Location",
                    format!("{}/auth/{}", ARGS.public_path_as_str(), notes[index].url_slug()),
                ))
                .finish();
        }

        let original_content = notes[index].content.to_owned();

        // decrypt content temporarily BEFORE incrementing read_count or writing to DB
        if !password.is_empty() && !original_content.is_empty() {
            match decrypt(&original_content, &password) {
                Ok(decrypted) => {
                    notes[index].content.replace_range(.., decrypted.as_str());
                }
                Err(_) => {
                    return HttpResponse::Found()
                        .append_header((
                            "Location",
                            format!("{}/auth/{}/incorrect", ARGS.public_path_as_str(), notes[index].url_slug()),
                        ))
                        .finish();
                }
            }
        }

        if !skip_increment {
            notes[index].read_count += 1;
            notes[index].last_read = now_secs();
        }

        // serve Note in template
        let response = HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
            PastaTemplate {
                note: &notes[index],
                args: &ARGS,
            }
            .render()
            .unwrap(),
        );

        if notes[index].content != original_content {
            notes[index].content = original_content;
        }

        // persist once after rendering with restored ciphertext
        if !skip_increment {
            let _ = update(&notes, &notes[index]);
        }

        return response;
    }

    // otherwise send Note not found error
    not_found_response()
}

#[post("/upload/{id}")]
pub async fn postpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let password = auth::password_from_multipart(payload).await?;
    Ok(pastaresponse(data, id, password, false))
}

#[post("/p/{id}")]
pub async fn postshortpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let password = auth::password_from_multipart(payload).await?;
    Ok(pastaresponse(data, id, password, false))
}

#[get("/upload/{id}")]
pub async fn getpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    req: HttpRequest,
) -> HttpResponse {
    let mut skip_increment = false;

    // the user attached an owner_token. likely they're the same user that created the Note
    // but let's verify it just in case
    if let Some(cookie) = req.cookie("owner_token") {
        let notes = data.notes.lock().unwrap();
        if verify_owner_token(cookie.value(), &id, &notes) {
            // yay, it really is the same user and their cookie isn't expired
            // so let's skip incrementing the read count
            skip_increment = true;
        }
    }

    pastaresponse(data, id, String::from(""), skip_increment)
}

// when creating a Note, the owner is issued a token with a 15-second expiration
// this token is used to avoid incrementing the read count of the Note when the owner views it
fn verify_owner_token(token: &str, id: &str, notes: &[Note]) -> bool {
    // decode the token
    if let Ok(numbers) = crate::util::hashids::HARSH.decode(token) {
        if numbers.len() == 2 {
            let expiry = numbers[0];
            let token_id = numbers[1];
            let timenow = now_secs().max(0) as u64;

            // verify the token is valid
            let target_id = if ARGS.hash_ids {
                hashid_to_u64(id).unwrap_or(0)
            } else {
                to_u64(id).unwrap_or(0)
            };

            let id_matched = if token_id == target_id && target_id != 0 {
                true
            } else {
                notes.iter().any(|p| {
                    p.id == token_id
                        && p.custom_slug
                            .as_deref()
                            .map(|s| s.eq_ignore_ascii_case(id))
                            == Some(true)
                })
            };

            if id_matched && expiry > timenow {
                // yay, it's valid
                return true;
            }
        }
    }
    false
}

#[get("/p/{id}")]
pub async fn getshortpasta(
    req: HttpRequest,
    data: web::Data<AppState>,
    id: web::Path<String>,
) -> HttpResponse {
    let mut skip_increment = false;
    if let Some(cookie) = req.cookie("owner_token") {
        let notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());
        if verify_owner_token(cookie.value(), &id, &notes) {
            skip_increment = true;
        }
    }
    pastaresponse(data, id, String::from(""), skip_increment)
}

#[get("/note/{id}")]
pub async fn getnote(
    req: HttpRequest,
    data: web::Data<AppState>,
    id: web::Path<String>,
) -> HttpResponse {
    let mut skip_increment = false;
    if let Some(cookie) = req.cookie("owner_token") {
        let notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());
        if verify_owner_token(cookie.value(), &id, &notes) {
            skip_increment = true;
        }
    }
    pastaresponse(data, id, String::from(""), skip_increment)
}

#[get("/n/{id}")]
pub async fn getshortnote(
    req: HttpRequest,
    data: web::Data<AppState>,
    id: web::Path<String>,
) -> HttpResponse {
    let mut skip_increment = false;
    if let Some(cookie) = req.cookie("owner_token") {
        let notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());
        if verify_owner_token(cookie.value(), &id, &notes) {
            skip_increment = true;
        }
    }
    pastaresponse(data, id, String::from(""), skip_increment)
}

fn urlresponse(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    // get access to the Note collection
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    let slug_str = id.into_inner();

    // remove expired notes (including this one if needed)
    remove_expired(&mut notes);

    let (index, found) = match Note::find_index(&notes, &slug_str) {
        Some(idx) => (idx, true),
        None => (0, false),
    };

    if found {
        // send redirect if it's a url Note
        if notes[index].note_type == "url" {
            notes[index].read_count += 1;
            notes[index].last_read = now_secs();
            let _ = update(&notes, &notes[index]);

            return HttpResponse::Found()
                .append_header(("Location", String::from(&notes[index].content)))
                .finish();
        }
    }

    // otherwise send Note not found error
    not_found_response()
}

#[get("/url/{id}")]
pub async fn redirecturl(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    urlresponse(data, id)
}

#[get("/u/{id}")]
pub async fn shortredirecturl(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    urlresponse(data, id)
}

#[get("/raw/{id}")]
pub async fn getrawpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
) -> Result<HttpResponse, Error> {
    // get access to the Note collection
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    let slug_str = id.into_inner();

    // remove expired notes (including this one if needed)
    remove_expired(&mut notes);

    let (index, found) = match Note::find_index(&notes, &slug_str) {
        Some(idx) => (idx, true),
        None => (0, false),
    };

    if found {
        if notes[index].encrypt_server {
            return Ok(HttpResponse::Found()
                .append_header((
                    "Location",
                    format!("{}/auth_raw/{}", ARGS.public_path_as_str(), notes[index].url_slug()),
                ))
                .finish());
        }

        // increment read count and update last read time in a single write
        notes[index].read_count += 1;
        notes[index].last_read = now_secs();
        let _ = update(&notes, &notes[index]);

        // send raw content of Note
        let response = Ok(HttpResponse::Ok()
            .content_type("text/plain; charset=utf-8")
            .body(notes[index].content.to_owned()));

        return response;
    }

    // otherwise send Note not found error as raw text
    Ok(HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(String::from("Upload not found! :-(")))
}

#[post("/raw/{id}")]
pub async fn postrawpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let password = auth::password_from_multipart(payload).await?;

    // get access to the Note collection
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    let slug_str = id.into_inner();

    // remove expired notes (including this one if needed)
    remove_expired(&mut notes);

    let (index, found) = match Note::find_index(&notes, &slug_str) {
        Some(idx) => (idx, true),
        None => (0, false),
    };

    if found {
        if notes[index].encrypt_server && password == *"" {
            return Ok(HttpResponse::Found()
                .append_header((
                    "Location",
                    format!("{}/auth_raw/{}", ARGS.public_path_as_str(), notes[index].url_slug()),
                ))
                .finish());
        }

        let original_content = notes[index].content.to_owned();

        // decrypt content temporarily BEFORE incrementing read_count or writing to DB
        if !password.is_empty() {
            match decrypt(&original_content, &password) {
                Ok(decrypted) => {
                    notes[index].content.replace_range(.., decrypted.as_str());
                }
                Err(_) => {
                    return Ok(HttpResponse::Found()
                        .append_header((
                            "Location",
                            format!("{}/auth_raw/{}/incorrect", ARGS.public_path_as_str(), notes[index].url_slug()),
                        ))
                        .finish());
                }
            }
        }

        // increment read count and update last read time
        notes[index].read_count += 1;
        notes[index].last_read = now_secs();

        // send raw content of Note
        let response = Ok(HttpResponse::Ok()
            .content_type("text/plain; charset=utf-8")
            .body(notes[index].content.to_owned()));

        if notes[index].content != original_content {
            notes[index].content = original_content;
        }

        // persist once with restored ciphertext
        let _ = update(&notes, &notes[index]);

        return response;
    }

    // otherwise send Note not found error as raw text
    Ok(HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(String::from("Upload not found! :-(")))
}
