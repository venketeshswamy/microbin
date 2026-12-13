use crate::args::{Args, ARGS};
use crate::note::Note;
use crate::util::auth::constant_time_eq;
use crate::util::misc::remove_expired;
use crate::util::version::{fetch_latest_version, Version, CURRENT_VERSION};
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::{get, post, web, Error, HttpResponse};
use askama::Template;
use futures::TryStreamExt;

#[derive(Template)]
#[template(path = "admin.html")]
struct AdminTemplate<'a> {
    notes: &'a Vec<Note>,
    args: &'a Args,
    status: &'a String,
    version_string: &'a String,
    message: &'a String,
    update: &'a Option<Version>,
}

#[get("/admin")]
pub async fn get_admin() -> Result<HttpResponse, Error> {
    return Ok(HttpResponse::Found()
        .append_header(("Location", format!("{}/auth_admin", ARGS.public_path_as_str())))
        .finish());
}

#[post("/admin")]
pub async fn post_admin(
    data: web::Data<AppState>,
    mut payload: Multipart,
) -> Result<HttpResponse, Error> {
    let mut username = String::from("");
    let mut password = String::from("");

    while let Some(mut field) = payload.try_next().await? {
        if field.name() == Some("username") {
            while let Some(chunk) = field.try_next().await? {
                username.push_str(&String::from_utf8_lossy(&chunk));
            }
        } else if field.name() == Some("password") {
            while let Some(chunk) = field.try_next().await? {
                password.push_str(&String::from_utf8_lossy(&chunk));
            }
        }
    }

    let user_ok = constant_time_eq(username.as_bytes(), ARGS.auth_admin_username.as_bytes());
    let pass_ok = constant_time_eq(password.as_bytes(), ARGS.auth_admin_password.as_bytes());
    if !(user_ok & pass_ok) {
        return Ok(HttpResponse::Found()
            .append_header(("Location", format!("{}/auth_admin/incorrect", ARGS.public_path_as_str())))
            .finish());
    }

    let update = if !ARGS.disable_update_checking {
        match fetch_latest_version().await {
            Ok(latest_version) if latest_version.newer_than_current() => Some(latest_version),
            _ => None,
        }
    } else {
        None
    };

    let mut notes = data.notes.lock().unwrap_or_else(|p| p.into_inner());

    remove_expired(&mut notes);

    // sort notes in reverse-chronological order of creation time
    notes.sort_by(|a, b| b.created.cmp(&a.created));

    // todo status report more sophisticated
    let mut status = "OK";
    let mut message = "";

    if ARGS.public_path.is_none() {
        status = "WARNING";
        message = "Warning: No public URL set with --public-path parameter. QR code and URL Copying functions have been disabled"
    }

    if *ARGS.auth_admin_username == "admin" && *ARGS.auth_admin_password == "m1cr0b1n" {
        status = "WARNING";
        message = "Warning: You are using the default admin login details. This is a security risk, please change them."
    }

    Ok(HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        AdminTemplate {
            notes: &notes,
            args: &ARGS,
            status: &String::from(status),
            version_string: &format!("{}", CURRENT_VERSION.long_title),
            message: &String::from(message),
            update: &update,
        }
        .render()
        .unwrap(),
    ))
}
