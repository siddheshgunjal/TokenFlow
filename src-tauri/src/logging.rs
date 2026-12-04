use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const EARLY_BUFFER_MAX_LINES: usize = 128;

struct RotatingFile {
    dir: PathBuf,
    max_bytes: u64,
    file: Option<File>,
    size: u64,
}

impl RotatingFile {
    fn open(dir: PathBuf, max_bytes: u64) -> io::Result<Self> {
        let active_path = dir.join("tokenflow.log");
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active_path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            dir,
            max_bytes,
            file: Some(file),
            size,
        })
    }

    fn write_bytes(&mut self, buf: &[u8]) {
        if buf.is_empty() {
            return;
        }

        if self.size.saturating_add(buf.len() as u64) > self.max_bytes {
            if let Some(mut existing) = self.file.take() {
                let _ = existing.flush();
            }
            let active_path = self.dir.join("tokenflow.log");
            let backup_path = self.dir.join("tokenflow.log.1");
            let _ = std::fs::rename(&active_path, &backup_path);
            self.file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&active_path)
                .ok();
            self.size = 0;
        }

        if let Some(file) = self.file.as_mut() {
            if file.write_all(buf).is_ok() {
                self.size = self.size.saturating_add(buf.len() as u64);
            }
        }
    }

    fn flush(&mut self) {
        if let Some(file) = self.file.as_mut() {
            let _ = file.flush();
        }
    }
}

#[derive(Default)]
struct SinkState {
    early_chunks: Vec<Vec<u8>>,
    file: Option<RotatingFile>,
}

static SINK: OnceLock<Mutex<SinkState>> = OnceLock::new();

fn sink() -> &'static Mutex<SinkState> {
    SINK.get_or_init(|| Mutex::new(SinkState::default()))
}

struct TeeMakeWriter;

struct TeeWriter;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter
    }
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        let mut state = sink().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = state.file.as_mut() {
            file.write_bytes(buf);
        } else if state.early_chunks.len() < EARLY_BUFFER_MAX_LINES {
            state.early_chunks.push(buf.to_vec());
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        let mut state = sink().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = state.file.as_mut() {
            file.flush();
        }
        Ok(())
    }
}

pub fn init() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("tokenflow=info,tower_http=warn")
            }),
        )
        .with_target(false)
        .with_ansi(false)
        .compact()
        .with_writer(TeeMakeWriter)
        .init();

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let current = std::thread::current();
        let thread = current.name().unwrap_or("unnamed");
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let payload = panic_info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| {
                panic_info
                    .payload()
                    .downcast_ref::<String>()
                    .map(String::as_str)
            })
            .unwrap_or("non-string panic payload");

        tracing::error!(thread, location, payload, "application thread panicked");
        if let Ok(mut state) = sink().lock() {
            if let Some(file) = state.file.as_mut() {
                file.flush();
            }
        }
        prev_hook(panic_info);
    }));
}

pub fn attach_log_dir(data_dir: &Path) {
    let logs_dir = data_dir.join("logs");
    if let Err(err) = std::fs::create_dir_all(&logs_dir) {
        tracing::warn!(%err, path = %logs_dir.display(), "could not create logs directory");
        return;
    }

    let active_path = logs_dir.join("tokenflow.log");
    let mut rotating = match RotatingFile::open(logs_dir, MAX_LOG_BYTES) {
        Ok(file) => file,
        Err(err) => {
            tracing::warn!(%err, path = %active_path.display(), "could not open log file");
            return;
        }
    };

    {
        let mut state = sink().lock().unwrap_or_else(|e| e.into_inner());
        for chunk in std::mem::take(&mut state.early_chunks) {
            rotating.write_bytes(&chunk);
        }
        rotating.flush();
        state.file = Some(rotating);
    }

    tracing::info!(
        path = %active_path.display(),
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        "file logger attached"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotating_file_caps_at_one_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut rf = RotatingFile::open(dir.path().to_path_buf(), 256).expect("open");

        let chunk1 = vec![b'a'; 120];
        rf.write_bytes(&chunk1);
        rf.flush();

        let active = dir.path().join("tokenflow.log");
        let backup = dir.path().join("tokenflow.log.1");
        assert!(active.exists());
        assert!(!backup.exists());
        assert_eq!(std::fs::read(&active).expect("read active").len(), 120);

        let chunk2 = vec![b'b'; 160];
        rf.write_bytes(&chunk2);
        rf.flush();

        assert!(backup.exists());
        assert_eq!(std::fs::read(&backup).expect("read backup"), chunk1);
        assert_eq!(std::fs::read(&active).expect("read active"), chunk2);

        let chunk3 = vec![b'c'; 160];
        rf.write_bytes(&chunk3);
        rf.flush();

        assert_eq!(std::fs::read(&backup).expect("read backup"), chunk2);
        assert_eq!(std::fs::read(&active).expect("read active"), chunk3);
        assert!(!dir.path().join("tokenflow.log.2").exists());
    }
}
