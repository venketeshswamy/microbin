use crate::args::Args;
use crate::endpoints::errors::ErrorTemplate;
use crate::util::db::update;
use crate::util::misc::{decrypt, encrypt, remove_expired};
use crate::{AppState, Note, ARGS};
use actix_multipart::Multipart;
use actix_web::error::ErrorBadRequest;
use actix_web::{get, post, web, Error, HttpResponse};
use askama::Template;
use bytes::BytesMut;
use futures::TryStreamExt;

#[derive(Template)]
#[template(path = "edit.html", escape = "none")]
struct EditTemplate<'a> {
    note: &'a Note,
    args: &'a Args,
    path: &'a String,
    status: &'a String,
}

fn not_found_response() -> HttpResponse {
    HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(
            ErrorTemplate { args: &ARGS }
                .render()
                .unwrap_or_else(|_| String::from("Not found")),
        )
}

#[get("/edit/{id}")]
pub async fn get_edit(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    let slug_str = id.into_inner();

    remove_expired(&mut notes);

    if let Some(i) = Note::find_index(&notes, &slug_str) {
        let note = &notes[i];
        if !note.editable {
            return HttpResponse::Found()
                .append_header(("Location", format!("{}/", ARGS.public_path_as_str())))
                .finish();
        }

        if note.encrypt_server {
            return HttpResponse::Found()
                .append_header((
                    "Location",
                    format!("{}/auth_edit_private/{}", ARGS.public_path_as_str(), note.id_as_animals()),
                ))
                .finish();
        }

        return HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
            EditTemplate {
                note,
                args: &ARGS,
                path: &String::from("edit"),
                status: &String::from(""),
            }
            .render()
            .unwrap(),
        );
    }

    not_found_response()
}

#[get("/edit/{id}/{status}")]
pub async fn get_edit_with_status(
    data: web::Data<AppState>,
    param: web::Path<(String, String)>,
) -> HttpResponse {
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    let (slug_str, status) = param.into_inner();

    remove_expired(&mut notes);

    if let Some(i) = Note::find_index(&notes, &slug_str) {
        let note = &notes[i];
        if !note.editable {
            return HttpResponse::Found()
                .append_header(("Location", format!("{}/", ARGS.public_path_as_str())))
                .finish();
        }

        if note.encrypt_server {
            return HttpResponse::Found()
                .append_header((
                    "Location",
                    format!("{}/auth_edit_private/{}", ARGS.public_path_as_str(), note.id_as_animals()),
                ))
                .finish();
        }

        return HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
            EditTemplate {
                note,
                args: &ARGS,
                path: &String::from("edit"),
                status: &status,
            }
            .render()
            .unwrap(),
        );
    }

    not_found_response()
}

#[post("/edit_private/{id}")]
pub async fn post_edit_private(
    data: web::Data<AppState>,
    id: web::Path<String>,
    mut payload: Multipart,
) -> Result<HttpResponse, Error> {
    let slug_str = id.into_inner();

    let mut password = String::from("");

    while let Some(mut field) = payload.try_next().await? {
        if field.name() == Some("password") {
            while let Some(chunk) = field.try_next().await? {
                password.push_str(&String::from_utf8_lossy(&chunk));
            }
        }
    }

    // get access to the Note collection
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    // remove expired notes (including this one if needed)
    remove_expired(&mut notes);

    let (index, found) = match Note::find_index(&notes, &slug_str) {
        Some(idx) => (idx, true),
        None => (0, false),
    };

    if found && notes[index].editable && !notes[index].encrypt_client {
        let original_content = notes[index].content.to_owned();

        // Require a valid password for private/readonly notes — never skip check on empty password
        if notes[index].private && notes[index].encrypt_server {
            if password.is_empty() {
                return Ok(HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!(
                            "{}/auth_edit_private/{}/incorrect",
                            ARGS.public_path_as_str(),
                            notes[index].url_slug()
                        ),
                    ))
                    .finish());
            }
            match decrypt(&original_content, &password) {
                Ok(decrypted) => {
                    notes[index].content.replace_range(.., decrypted.as_str());
                }
                Err(_) => {
                    return Ok(HttpResponse::Found()
                        .append_header((
                            "Location",
                            format!(
                                "{}/auth_edit_private/{}/incorrect",
                                ARGS.public_path_as_str(),
                                notes[index].url_slug()
                            ),
                        ))
                        .finish());
                }
            }
        } else if notes[index].readonly {
            let key_ok = !password.is_empty()
                && notes[index]
                    .encrypted_key
                    .as_deref()
                    .and_then(|ek| decrypt(ek, &password).ok())
                    .map(|dk| dk == notes[index].id.to_string())
                    .unwrap_or(false);
            if !key_ok {
                return Ok(HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!(
                            "{}/auth_edit_private/{}/incorrect",
                            ARGS.public_path_as_str(),
                            notes[index].url_slug()
                        ),
                    ))
                    .finish());
            }
        }

        // serve Note in template
        let response = HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
            EditTemplate {
                note: &notes[index],
                args: &ARGS,
                path: &String::from("submit_edit_private"),
                status: &String::from(""),
            }
            .render()
            .unwrap(),
        );

        if notes[index].content != original_content {
            notes[index].content = original_content;
        }

        return Ok(response);
    }
    Ok(not_found_response())
}

#[post("/submit_edit_private/{id}")]
pub async fn post_submit_edit_private(
    data: web::Data<AppState>,
    id: web::Path<String>,
    mut payload: Multipart,
) -> Result<HttpResponse, Error> {
    let slug_str = id.into_inner();

    let mut password = String::from("");
    let mut new_content = String::from("");

    while let Some(mut field) = payload.try_next().await? {
        if field.name() == Some("content") {
            let mut buf = BytesMut::new();
            while let Some(chunk) = field.try_next().await? {
                buf.extend_from_slice(&chunk);
            }
            if !buf.is_empty() {
                new_content = String::from_utf8(buf.to_vec())
                    .map_err(|_| ErrorBadRequest("Invalid UTF-8 in content"))?;
            }
        }
        if field.name() == Some("password") {
            while let Some(chunk) = field.try_next().await? {
                password.push_str(&String::from_utf8_lossy(&chunk));
            }
        }
    }

    // get access to the Note collection
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    // remove expired notes (including this one if needed)
    remove_expired(&mut notes);

    let (index, found) = match Note::find_index(&notes, &slug_str) {
        Some(idx) => (idx, true),
        None => (0, false),
    };

    if found && notes[index].editable && !notes[index].encrypt_client {
        if notes[index].readonly {
            let key_ok = notes[index]
                .encrypted_key
                .as_deref()
                .and_then(|ek| decrypt(ek, &password).ok())
                .map(|dk| dk == notes[index].id.to_string())
                .unwrap_or(false);
            if key_ok {
                notes[index].content.replace_range(.., &new_content);
                let _ = update(&notes, &notes[index]);
            } else {
                return Ok(HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!("{}/edit/{}/incorrect", ARGS.public_path_as_str(), notes[index].url_slug()),
                    ))
                    .finish());
            }
        } else if notes[index].private {
            let res = decrypt(&notes[index].content, &password);
            if res.is_ok() {
                notes[index]
                    .content
                    .replace_range(.., &encrypt(&new_content, &password));
                // save Note in database
                let _ = update(&notes, &notes[index]);
            } else {
                return Ok(HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!(
                            "{}/auth_edit_private/{}/incorrect",
                            ARGS.public_path_as_str(),
                            notes[index].url_slug()
                        ),
                    ))
                    .finish());
            }
        }

        return Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!("{}/auth/{}/success", ARGS.public_path_as_str(), notes[index].url_slug()),
            ))
            .finish());
    }
    Ok(not_found_response())
}

#[post("/edit/{id}")]
pub async fn post_edit(
    data: web::Data<AppState>,
    id: web::Path<String>,
    mut payload: Multipart,
) -> Result<HttpResponse, Error> {
    let slug_str = id.into_inner();

    let mut new_content = String::from("");
    let mut password = String::from("");

    while let Some(mut field) = payload.try_next().await? {
        if field.name() == Some("content") {
            let mut buf = BytesMut::new();
            while let Some(chunk) = field.try_next().await? {
                buf.extend_from_slice(&chunk);
            }
            if !buf.is_empty() {
                new_content = String::from_utf8(buf.to_vec())
                    .map_err(|_| ErrorBadRequest("Invalid UTF-8 in content"))?;
            }
        }
        if field.name() == Some("password") {
            while let Some(chunk) = field.try_next().await? {
                password.push_str(&String::from_utf8_lossy(&chunk));
            }
        }
    }

    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    remove_expired(&mut notes);

    if let Some(i) = Note::find_index(&notes, &slug_str) {
        let note = &notes[i];
        if note.editable && !note.encrypt_client {
            if notes[i].readonly || notes[i].encrypt_server {
                let key_ok = !password.is_empty()
                    && notes[i]
                        .encrypted_key
                        .as_deref()
                        .and_then(|ek| decrypt(ek, &password).ok())
                        .is_some();
                if key_ok {
                    notes[i].content.replace_range(.., &new_content);
                    // save Note in database
                    let _ = update(&notes, &notes[i]);
                } else {
                    return Ok(HttpResponse::Found()
                        .append_header((
                            "Location",
                            format!("{}/edit/{}/incorrect", ARGS.public_path_as_str(), note.url_slug()),
                        ))
                        .finish());
                }
            } else {
                notes[i].content.replace_range(.., &new_content);
                // save Note in database
                let _ = update(&notes, &notes[i]);
            }

            return Ok(HttpResponse::Found()
                .append_header((
                    "Location",
                    format!(
                        "{}/note/{}",
                        ARGS.public_path_as_str(),
                        notes[i].url_slug()
                    ),
                ))
                .finish());
        }
    }

    Ok(not_found_response())
}
