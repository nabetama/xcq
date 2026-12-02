use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use chrono::Local;

/// Create the log directory (if missing) and open a new unique log file named
/// `<YYYYMMDD-HHMMSS>-<action>.log`. Never overwrites an existing file.
pub fn create_log_file(log_dir: &Path, action: &str) -> io::Result<(File, PathBuf)> {
    fs::create_dir_all(log_dir)?;
    let timestamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
    create_log_file_with_timestamp(log_dir, &timestamp, action)
}

pub fn create_log_file_with_timestamp(
    log_dir: &Path,
    timestamp: &str,
    action: &str,
) -> io::Result<(File, PathBuf)> {
    let safe_action: String = action
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let safe_action = if safe_action.is_empty() {
        "build"
    } else {
        safe_action.as_str()
    };

    for attempt in 0u32..1000 {
        let filename = if attempt == 0 {
            format!("{timestamp}-{safe_action}.log")
        } else {
            format!("{timestamp}-{safe_action}-{attempt}.log")
        };
        let path = log_dir.join(filename);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique log file name",
    ))
}
