use crate::args::ARGS;
use crate::note::Note;
use crate::util::misc::remove_expired;
use crate::AppState;
use actix_web::{get, web, Error, HttpResponse};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use zip::write::SimpleFileOptions;
use std::io::Seek;

#[get("/archive/{id}")]
pub async fn get_archive(
    id: web::Path<String>,
    data: web::Data<AppState>,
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
        let note = &notes[index];

        // Create a temporary file for the zip
        let zip_file = tempfile::tempfile()?;
        let mut zip = zip::ZipWriter::new(zip_file);

        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(0o755);

        // Helper to add file to zip
        let mut add_file_to_zip = |name: &str, path: PathBuf| -> Result<(), std::io::Error> {
            zip.start_file(name, options)?;
            let mut f = File::open(path)?;
            let mut buffer = Vec::new();
            f.read_to_end(&mut buffer)?;
            zip.write_all(&buffer)?;
            Ok(())
        };

        // Add primary file
        if let Some(file) = &note.file {
            let file_path = if note.encrypt_server {
                // If encrypted, we download the encrypted data
                 format!(
                    "{}/attachments/{}/{}.enc",
                    ARGS.data_dir,
                    note.id_as_animals(),
                    file.name()
                )
            } else {
                 format!(
                    "{}/attachments/{}/{}",
                    ARGS.data_dir,
                    note.id_as_animals(),
                    file.name()
                )
            };
            
            // Check if .enc exists, if not try legacy data.enc for encrypted
             let mut final_path = PathBuf::from(&file_path);
             if note.encrypt_server && !final_path.exists() {
                  final_path = PathBuf::from(format!(
                    "{}/attachments/{}/data.enc",
                    ARGS.data_dir,
                    note.id_as_animals()
                ));
             }

            if final_path.exists() {
                 let filename = if note.encrypt_server {
                     format!("{}.enc", file.name())
                 } else {
                     file.name().to_string()
                 };
                add_file_to_zip(&filename, final_path)?;
            }
        }

        // Add attachments
        if let Some(attachments) = &note.attachments {
            for file in attachments {
                 let file_path = if note.encrypt_server {
                    format!(
                        "{}/attachments/{}/{}.enc",
                        ARGS.data_dir,
                        note.id_as_animals(),
                        file.name()
                    )
                } else {
                    format!(
                        "{}/attachments/{}/{}",
                        ARGS.data_dir,
                        note.id_as_animals(),
                        file.name()
                    )
                };
                 let final_path = PathBuf::from(&file_path);
                 if final_path.exists() {
                     let filename = if note.encrypt_server {
                         format!("{}.enc", file.name())
                     } else {
                         file.name().to_string()
                     };
                    add_file_to_zip(&filename, final_path)?;
                 }
            }
        }

        let mut zip_file = zip.finish().map_err(actix_web::error::ErrorInternalServerError)?;
        
        // Read the zip back into a buffer to send
        zip_file.seek(std::io::SeekFrom::Start(0))?;
        let mut buffer = Vec::new();
        zip_file.read_to_end(&mut buffer)?;

        return Ok(HttpResponse::Ok()
            .content_type("application/zip")
            .append_header((
                "Content-Disposition",
                format!("attachment; filename=\"{}.zip\"", note.id_as_animals()),
            ))
            .body(buffer));
    }

    Ok(HttpResponse::NotFound().finish())
}
