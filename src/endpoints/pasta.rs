use crate::args::{Args, ARGS};
use crate::endpoints::errors::ErrorTemplate;
use crate::note::Note;
use crate::util::animalnumbers::to_u64;
use crate::util::auth;
use crate::util::db::update;
use crate::util::hashids::to_u64 as hashid_to_u64;
use crate::util::misc::remove_expired;
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::{get, post, web, Error, HttpRequest, HttpResponse};
use askama::Template;
use magic_crypt::{new_magic_crypt, MagicCryptTrait};

use std::time::{SystemTime, UNIX_EPOCH};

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
    let mut notes = data.notes.lock().unwrap();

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
                    format!("{}/auth/{}", ARGS.public_path_as_str(), notes[index].id_as_animals()),
                ))
                .finish();
        }

        if !skip_increment {
            // increment read count
            notes[index].read_count += 1;

            // save the updated read count
            let _ = update(&notes, &notes[index]);
        }

        let original_content = notes[index].content.to_owned();

        // decrypt content temporarily
        if password != *"" && !original_content.is_empty() {
            let res = decrypt(&original_content, &password);
            if let Ok(..) = res {
                notes[index]
                    .content
                    .replace_range(.., res.unwrap().as_str());
            } else {
                return HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!("{}/auth/{}/incorrect", ARGS.public_path_as_str(), notes[index].id_as_animals()),
                    ))
                    .finish();
            }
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

        // get current unix time in seconds
        let timenow: i64 = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(n) => n.as_secs(),
            Err(_) => {
                log::error!("SystemTime before UNIX EPOCH!");
                0
            }
        } as i64;

        // update last read time
        notes[index].last_read = timenow;

        // save the updated read count
        let _ = update(&notes, &notes[index]);

        return response;
    }

    // otherwise send Note not found error
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(ErrorTemplate { args: &ARGS }.render().unwrap())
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
            let timenow = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();

            // verify the token is valid
            let target_id = if ARGS.hash_ids {
                hashid_to_u64(id).unwrap_or(0)
            } else {
                to_u64(id).unwrap_or(0)
            };

            let id_matched = if token_id == target_id {
                true
            } else {
                notes.iter().any(|p| p.id == token_id && p.custom_slug.as_deref() == Some(id))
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
pub async fn getshortpasta(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    pastaresponse(data, id, String::from(""), false)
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
pub async fn getshortnote(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    pastaresponse(data, id, String::from(""), false)
}

fn urlresponse(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    // get access to the Note collection
    let mut notes = data.notes.lock().unwrap();

    let slug_str = id.into_inner();

    // remove expired notes (including this one if needed)
    remove_expired(&mut notes);

    let (index, found) = match Note::find_index(&notes, &slug_str) {
        Some(idx) => (idx, true),
        None => (0, false),
    };

    if found {
        // increment read count
        notes[index].read_count += 1;

        // save the updated read count
        let _ = update(&notes, &notes[index]);

        // send redirect if it's a url Note
        if notes[index].note_type == "url" {
            let response = HttpResponse::Found()
                .append_header(("Location", String::from(&notes[index].content)))
                .finish();

            // get current unix time in seconds
            let timenow: i64 = match SystemTime::now().duration_since(UNIX_EPOCH) {
                Ok(n) => n.as_secs(),
                Err(_) => {
                    log::error!("SystemTime before UNIX EPOCH!");
                    0
                }
            } as i64;

            // update last read time
            notes[index].last_read = timenow;

            // save the updated read count
            let _ = update(&notes, &notes[index]);

            return response;
        // send error if we're trying to open a non-url Note as a redirect
        } else {
            return HttpResponse::Ok()
                .content_type("text/html; charset=utf-8")
                .body(ErrorTemplate { args: &ARGS }.render().unwrap());
        }
    }

    // otherwise send Note not found error
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(ErrorTemplate { args: &ARGS }.render().unwrap())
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
    let mut notes = data.notes.lock().unwrap();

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
                    format!("{}/auth_raw/{}", ARGS.public_path_as_str(), notes[index].id_as_animals()),
                ))
                .finish());
        }

        // increment read count
        notes[index].read_count += 1;

        // save the updated read count
        let _ = update(&notes, &notes[index]);

        // get current unix time in seconds
        let timenow: i64 = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(n) => n.as_secs(),
            Err(_) => {
                log::error!("SystemTime before UNIX EPOCH!");
                0
            }
        } as i64;

        // update last read time
        notes[index].last_read = timenow;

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
    let mut notes = data.notes.lock().unwrap();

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
                    format!("{}/auth/{}", ARGS.public_path_as_str(), notes[index].id_as_animals()),
                ))
                .finish());
        }

        // increment read count
        notes[index].read_count += 1;

        // save the updated read count
        let _ = update(&notes, &notes[index]);

        let original_content = notes[index].content.to_owned();

        // decrypt content temporarily
        if password != *"" {
            let res = decrypt(&original_content, &password);
            if res.is_ok() {
                notes[index]
                    .content
                    .replace_range(.., res.unwrap().as_str());
            } else {
                return Ok(HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!("{}/auth/{}/incorrect", ARGS.public_path_as_str(), notes[index].id_as_animals()),
                    ))
                    .finish());
            }
        }

        // get current unix time in seconds
        let timenow: i64 = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(n) => n.as_secs(),
            Err(_) => {
                log::error!("SystemTime before UNIX EPOCH!");
                0
            }
        } as i64;

        // update last read time
        notes[index].last_read = timenow;

        // save the updated read count
        let _ = update(&notes, &notes[index]);

        // send raw content of Note
        let response = Ok(HttpResponse::Ok()
            .content_type("text/plain; charset=utf-8")
            .body(notes[index].content.to_owned()));

        if notes[index].content != original_content {
            notes[index].content = original_content;
        }

        return response;
    }

    // otherwise send Note not found error as raw text
    Ok(HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(String::from("Upload not found! :-(")))
}

fn decrypt(text_str: &str, key_str: &str) -> Result<String, magic_crypt::MagicCryptError> {
    let mc = new_magic_crypt!(key_str, 256);

    mc.decrypt_base64_to_string(text_str)
}
