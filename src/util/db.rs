use std::io;

use crate::{args::ARGS, note::Note};

#[cfg(not(feature = "default"))]
const PANIC_MSG: &str = "Cannot run without --json-db: this binary was compiled without rusqlite support.";

#[cfg(feature = "default")]
pub fn read_all() -> Vec<Note> {
    if ARGS.json_db {
        super::db_json::read_all()
    } else {
        super::db_sqlite::read_all()
    }
}

#[cfg(not(feature = "default"))]
pub fn read_all() -> Vec<Note> {
    if ARGS.json_db {
        super::db_json::read_all()
    } else {
        panic!("{}", PANIC_MSG);
    }
}

pub fn insert(all_notes: &[Note], new_note: &Note) -> io::Result<()> {
    if ARGS.json_db {
        super::db_json::save_all(all_notes)
    } else {
        #[cfg(feature = "default")]
        {
            super::db_sqlite::insert(new_note)
        }
        #[cfg(not(feature = "default"))]
        {
            let _ = new_note;
            Err(io::Error::new(io::ErrorKind::Unsupported, PANIC_MSG))
        }
    }
}

pub fn update(all_notes: &[Note], note: &Note) -> io::Result<()> {
    if ARGS.json_db {
        super::db_json::save_all(all_notes)
    } else {
        #[cfg(feature = "default")]
        {
            super::db_sqlite::update(note)
        }
        #[cfg(not(feature = "default"))]
        {
            let _ = note;
            Err(io::Error::new(io::ErrorKind::Unsupported, PANIC_MSG))
        }
    }
}

pub fn replace_all(all_notes: &[Note]) -> io::Result<()> {
    if ARGS.json_db {
        super::db_json::save_all(all_notes)
    } else {
        #[cfg(feature = "default")]
        {
            super::db_sqlite::replace_all(all_notes)
        }
        #[cfg(not(feature = "default"))]
        {
            Err(io::Error::new(io::ErrorKind::Unsupported, PANIC_MSG))
        }
    }
}

pub fn delete(all_notes: &[Note], id: u64) -> io::Result<()> {
    if ARGS.json_db {
        super::db_json::save_all(all_notes)
    } else {
        #[cfg(feature = "default")]
        {
            super::db_sqlite::delete_by_id(id)
        }
        #[cfg(not(feature = "default"))]
        {
            let _ = id;
            Err(io::Error::new(io::ErrorKind::Unsupported, PANIC_MSG))
        }
    }
}
