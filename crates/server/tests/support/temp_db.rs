//! A file database in the temp folder that is deleted, with its WAL files, when the guard drops,
//! so a failing test leaves nothing behind.

use std::path::PathBuf;

pub struct TempDb {
    path: PathBuf,
}

impl TempDb {
    pub fn new() -> TempDb {
        TempDb {
            path: std::env::temp_dir().join(format!("padel-{}.db", uuid::Uuid::new_v4())),
        }
    }

    /// The URL to pass to `db::connect`.
    pub fn url(&self) -> String {
        format!("sqlite://{}?mode=rwc", self.path.display())
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}
