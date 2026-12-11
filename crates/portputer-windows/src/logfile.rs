//! The log: %LOCALAPPDATA%\Portputer\Logs\Portputer.log. Past 1 MB it's
//! moved to Portputer.old.log, replacing the one before, and started again.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Mutex;

const LIMIT: u64 = 1024 * 1024;

struct LogFile {
    path: PathBuf,
    file: Option<File>,
    len: u64,
}

impl LogFile {
    fn open(path: PathBuf) -> LogFile {
        let file = OpenOptions::new().create(true).append(true).open(&path).ok();
        let len = file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
        LogFile { path, file, len }
    }

    fn rotate(&mut self) {
        self.file = None;
        let _ = std::fs::rename(&self.path, self.path.with_extension("old.log"));
        *self = LogFile::open(std::mem::take(&mut self.path));
    }
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.len >= LIMIT {
            self.rotate();
        }
        let Some(file) = self.file.as_mut() else { return Ok(buf.len()) };
        let n = file.write(buf)?;
        self.len += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), |f| f.flush())
    }
}

/// Sends tracing's output, and panics, to the log. RUST_LOG sets the level
/// (default info).
pub fn start() {
    let dir = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Portputer").join("Logs");
    let _ = std::fs::create_dir_all(&dir);
    let file = LogFile::open(dir.join("Portputer.log"));
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .init();
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("{info}");
        default(info);
    }));
    tracing::info!("Portputer {} started", env!("CARGO_PKG_VERSION"));
}
