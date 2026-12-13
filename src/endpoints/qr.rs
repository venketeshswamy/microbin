use crate::args::{Args, ARGS};
use crate::endpoints::errors::ErrorTemplate;
use crate::note::Note;
use crate::util::misc::{self, remove_expired};
use crate::AppState;
use actix_web::{get, web, HttpResponse};
use askama::Template;

#[derive(Template)]
#[template(path = "qr.html", escape = "none")]
struct QRTemplate<'a> {
    qr: &'a String,
    note: &'a Note,
    args: &'a Args,
}

#[get("/qr/{id}")]
pub async fn getqr(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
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
        // generate the QR code as an SVG - if its a file or text notes, this will point to the /upload endpoint, otherwise to the /url endpoint, essentially directly taking the user to the url stored in the Note
        let svg = misc::string_to_qr_svg(&match notes[index].note_type.as_str() {
            "url" => match ARGS.short_path.as_ref() {
                Some(short) => format!("{short}/u/{slug_str}"),
                _ => format!("{}/url/{}", &ARGS.public_path_as_str(), &slug_str),
            },
            _ => match ARGS.short_path.as_ref() {
                Some(short) => format!("{short}/p/{slug_str}"),
                _ => format!("{}/upload/{}", &ARGS.public_path_as_str(), &slug_str),
            },
        });

        // serve qr code in template
        return HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
            QRTemplate {
                qr: &svg,
                note: &notes[index],
                args: &ARGS,
            }
            .render()
            .unwrap(),
        );
    }

    // otherwise
    // send Note not found error
    HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(ErrorTemplate { args: &ARGS }.render().unwrap_or_else(|_| String::from("Not found")))
}
