//! Local-only bounded file logger (P5). Never uploads logs or records tokens/URLs.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 1024 * 1024;

pub struct LocalLogger {
    path: PathBuf,
    lock: Mutex<()>,
}

impl LocalLogger {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    pub fn log(&self, level: &str, message: &str) {
        let Ok(_guard) = self.lock.lock() else {
            return;
        };
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(meta) = fs::metadata(&self.path)
            && meta.len() >= MAX_LOG_BYTES
        {
            let backup = self.path.with_extension("log.1");
            let _ = fs::remove_file(&backup);
            let _ = fs::rename(&self.path, backup);
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let sanitized = message.replace(['\r', '\n'], " ");
            let _ = writeln!(file, "[{secs}] [{level}] {sanitized}");
        }
    }
}
