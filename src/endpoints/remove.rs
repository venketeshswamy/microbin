use actix_multipart::Multipart;
use actix_web::{get, post, web, Error, HttpResponse};

use crate::args::ARGS;
use crate::endpoints::errors::ErrorTemplate;
use crate::note::Note;

use crate::util::auth;
use crate::util::db::delete;
use crate::util::misc::{decrypt, remove_expired};
use crate::AppState;
use askama::Template;
use std::fs;

#[get("/remove/{id}")]
pub async fn remove(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    remove_expired(&mut notes);

    let slug_str = id.into_inner();

    if let Some(i) = Note::find_index(&notes, &slug_str) {
        let note = &notes[i];
        let pasta_id = note.id;
        // if it's encrypted or read-only, it needs password to be deleted
        // OR if it is not editable (public immutable), it needs admin password to be deleted
        if note.encrypt_server || note.readonly || !note.editable {
            return HttpResponse::Found()
                .append_header((
                    "Location",
                    format!("{}/auth_remove_private/{}", ARGS.public_path_as_str(), note.id_as_animals()),
                ))
                .finish();
        }

        // remove the directory and all its contents
        if fs::remove_dir_all(format!(
            "{}/attachments/{}/",
            ARGS.data_dir,
            note.id_as_animals()
        ))
        .is_err()
        {
            log::error!("Failed to delete directory for {}!", note.id_as_animals())
        }

        // remove it from in-memory Note list
        notes.remove(i);

        let _ = delete(&notes, pasta_id);

        return HttpResponse::Found()
            .append_header(("Location", format!("{}/list", ARGS.public_path_as_str())))
            .finish();
    }

    HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(ErrorTemplate { args: &ARGS }.render().unwrap_or_else(|_| String::from("Not found")))
}

#[post("/remove/{id}")]
pub async fn post_remove(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let slug_str = id.into_inner();

    let password = auth::password_from_multipart(payload).await?;

    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    remove_expired(&mut notes);

    if let Some(i) = Note::find_index(&notes, &slug_str) {
        let pasta_id = notes[i].id;
        if notes[i].readonly || notes[i].encrypt_server || !notes[i].editable {
            if password != *"" {
                let mut is_password_correct = false;

                if auth::constant_time_eq(password.as_bytes(), ARGS.auth_admin_password.as_bytes()) {
                    is_password_correct = true;
                }

                // if it is read-only, the content is not encrypted, but the key is
                if !is_password_correct && notes[i].readonly {
                    if let Some(ref encrypted_key) = notes[i].encrypted_key {
                        let res = decrypt(encrypted_key, &password);
                        if let Ok(decrypted_key) = res {
                            if decrypted_key == pasta_id.to_string() {
                                is_password_correct = true;
                            }
                        }
                    }
                } else if !is_password_correct && notes[i].encrypt_server {
                    // if it is not read-only, the content is encrypted
                    let res = decrypt(notes[i].content.to_owned().as_str(), &password);
                    if res.is_ok() {
                        is_password_correct = true;
                    }
                }

                if is_password_correct {
                    // remove the directory and all its contents
                    if fs::remove_dir_all(format!(
                        "{}/attachments/{}/",
                        ARGS.data_dir,
                        notes[i].id_as_animals()
                    ))
                    .is_err()
                    {
                        log::error!("Failed to delete directory for {}!", notes[i].id_as_animals())
                    }

                    // remove it from in-memory Note list
                    notes.remove(i);

                    let _ = delete(&notes, pasta_id);

                    return Ok(HttpResponse::Found()
                        .append_header((
                            "Location",
                            format!("{}/list", ARGS.public_path_as_str()),
                        ))
                        .finish());
                } else {
                    return Ok(HttpResponse::Found()
                        .append_header((
                            "Location",
                            format!("{}/auth_remove_private/{}/incorrect", ARGS.public_path_as_str(), notes[i].url_slug()),
                        ))
                        .finish());
                }
            } else {
                return Ok(HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!("{}/auth_remove_private/{}/incorrect", ARGS.public_path_as_str(), notes[i].url_slug()),
                    ))
                    .finish());
            }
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

    Ok(HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(ErrorTemplate { args: &ARGS }.render().unwrap_or_else(|_| String::from("Not found"))))
}
