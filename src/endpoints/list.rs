use actix_web::{get, web, HttpResponse};
use askama::Template;

use crate::args::{Args, ARGS};
use crate::note::Note;
use crate::util::misc::remove_expired;
use crate::AppState;

#[derive(Template)]
#[template(path = "list.html")]
struct ListTemplate<'a> {
    notes: &'a Vec<Note>,
    args: &'a Args,
}

#[get("/list")]
pub async fn list(data: web::Data<AppState>) -> HttpResponse {
    if ARGS.no_listing {
        return HttpResponse::Found()
            .append_header(("Location", format!("{}/", ARGS.public_path_as_str())))
            .finish();
    }

    let mut notes = data
        .notes
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    remove_expired(&mut notes);

    // Sort notes in reverse-chronological order of creation time
    notes.sort_by(|a, b| b.created.cmp(&a.created));

    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        ListTemplate {
            notes: &notes,
            args: &ARGS,
        }
        .render()
        .unwrap_or_else(|_| String::from("Failed to render notes list.")),
    )
}
