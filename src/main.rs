extern crate core;

use crate::args::ARGS;
use crate::endpoints::{
    admin, archive, auth_admin, auth_upload, create, edit, errors, file, guide, list, login,
    pasta as note_endpoint, qr, remove, static_resources,
};
use crate::note::Note;
use crate::util::auth::{auth_enabled, AuthMiddleware};
use crate::util::db::read_all;
use crate::util::telemetry::start_telemetry_thread;
use actix_web::middleware::Condition;
use actix_web::{middleware, web, App, HttpServer};
use chrono::Local;
use env_logger::Builder;
use log::LevelFilter;
use std::fs;
use std::io::Write;
use std::sync::Mutex;

pub mod args;
pub mod note;

pub mod util {
    pub mod animalnumbers;
    pub mod auth;
    pub mod db;
    pub mod db_json;
    #[cfg(feature = "default")]
    pub mod db_sqlite;
    pub mod hashids;
    pub mod http_client;
    pub mod misc;
    pub mod syntaxhighlighter;
    pub mod telemetry;
    pub mod version;
}

pub mod endpoints {
    pub mod admin;
    pub mod archive;
    pub mod auth_admin;
    pub mod auth_upload;
    pub mod create;
    pub mod edit;
    pub mod errors;
    pub mod file;
    pub mod guide;
    pub mod list;
    pub mod login;
    pub mod pasta;
    pub mod qr;
    pub mod remove;
    pub mod static_resources;
}

pub struct AppState {
    pub notes: Mutex<Vec<Note>>,
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    Builder::new()
        .format(|buf, record| {
            writeln!(
                buf,
                "{} [{}] - {}",
                Local::now().format("%Y-%m-%dT%H:%M:%S"),
                record.level(),
                record.args()
            )
        })
        .filter(None, LevelFilter::Info)
        .init();

    log::info!(
        "Notes app starting on http://{}:{} (data_dir: {}, db: {})",
        ARGS.bind,
        ARGS.port,
        ARGS.data_dir,
        if ARGS.json_db { "json" } else { "sqlite" }
    );

    if *ARGS.auth_admin_password == "m1cr0b1n" {
        log::warn!("Using default admin password ('m1cr0b1n'). Set MICROBIN_ADMIN_PASSWORD for better security.");
    }
    if !auth_enabled() && ARGS.bind.is_unspecified() {
        log::warn!("Listening on 0.0.0.0 without login configured. Set MICROBIN_BASIC_AUTH_USERNAME and MICROBIN_BASIC_AUTH_PASSWORD if exposed beyond localhost.");
    }

    for subdir in ["public", "attachments"] {
        let dir = format!("{}/{}", ARGS.data_dir, subdir);
        fs::create_dir_all(&dir).unwrap_or_else(|error| {
            log::error!("Couldn't create data directory {}: {:?}", dir, error);
            panic!("Couldn't create data directory {}: {:?}", dir, error);
        });
    }

    let data = web::Data::new(AppState {
        notes: Mutex::new(read_all()),
    });

    if !ARGS.disable_telemetry {
        start_telemetry_thread();
    }

    HttpServer::new(move || {
        App::new()
            .app_data(data.clone())
            .wrap(middleware::NormalizePath::trim())
            .wrap(middleware::Logger::new(
                r#"%{r}a "%r" %s %b "%{Referer}i" "%{User-Agent}i" %T"#,
            ))
            // Auth & static public routes
            .service(login::get_login)
            .service(login::post_login)
            .service(login::get_logout)
            .service(login::post_logout)
            .service(static_resources::static_resources)
            // Public / note-level access routes (supports /note/{id}, /n/{id}, /upload/{id}, /p/{id})
            .service(note_endpoint::getnote)
            .service(note_endpoint::getpasta)
            .service(note_endpoint::postpasta)
            .service(note_endpoint::getshortnote)
            .service(note_endpoint::getshortpasta)
            .service(note_endpoint::postshortpasta)
            .service(note_endpoint::getrawpasta)
            .service(note_endpoint::postrawpasta)
            .service(note_endpoint::redirecturl)
            .service(note_endpoint::shortredirecturl)
            .service(qr::getqr)
            .service(file::get_file)
            .service(archive::get_archive)
            .service(file::post_secure_file)
            .service(guide::guide)
            .service(auth_upload::auth_file_with_status)
            .service(auth_upload::auth_upload_with_status)
            .service(auth_upload::auth_raw_pasta_with_status)
            .service(auth_upload::auth_edit_private_with_status)
            .service(auth_upload::auth_remove_private_with_status)
            .service(auth_upload::auth_file)
            .service(auth_upload::auth_upload)
            .service(auth_upload::auth_raw_pasta)
            .service(auth_upload::auth_edit_private)
            .service(auth_upload::auth_remove_private)
            // Protected app routes (accepts signed session cookie OR HTTP Basic Auth)
            .service(
                web::scope("")
                    .wrap(Condition::new(auth_enabled(), AuthMiddleware))
                    .service(create::index)
                    .service(auth_admin::auth_admin)
                    .service(auth_admin::auth_admin_with_status)
                    .service(edit::get_edit)
                    .service(edit::get_edit_with_status)
                    .service(edit::post_edit)
                    .service(edit::post_edit_private)
                    .service(edit::post_submit_edit_private)
                    .service(admin::get_admin)
                    .service(admin::post_admin)
                    .service(remove::remove)
                    .service(remove::post_remove)
                    .service(list::list)
                    .service(web::resource("/upload").route(web::post().to(create::create)))
                    .service(web::resource("/note").route(web::post().to(create::create)))
                    .service(create::index_with_status),
            )
            .default_service(web::route().to(errors::not_found))
    })
    .bind((ARGS.bind, ARGS.port))?
    .workers(ARGS.threads as usize)
    .run()
    .await
}
