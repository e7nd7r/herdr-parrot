//! Log output: what is shown, what never can be, and where it goes.

use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError},
    thread,
    time::Duration,
};

use file_rotate::{ContentLimit, FileRotate, compression::Compression, suffix::AppendCount};
use tracing::{Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{
    EnvFilter, Layer,
    filter::{FilterExt, Targets},
    fmt::MakeWriter,
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

/// Size after which a log file is set aside. One line may go past it.
const MAX_FILE_BYTES: u64 = 10_000_000;
/// Older files kept beside the current one: `.1`, the newest, to `.4`.
const OLD_FILES: usize = 4;

/// Crates that log headers or message bodies below `WARN`.
const CAPPED: [&str; 10] = [
    "rmcp",
    "hyper",
    "hyper_util",
    "hyper_rustls",
    "h2",
    "reqwest",
    "rustls",
    "axum",
    "tower",
    "tower_http",
];

/// Logs to `file`, else to stderr, with the level from `RUST_LOG` (default
/// `info`). Panics go to `file` too: a service has no stderr to show them on.
///
/// # Errors
///
/// When `file` cannot be written.
pub fn init(file: Option<&Path>) -> io::Result<()> {
    let directives = std::env::var("RUST_LOG").unwrap_or_default();
    let Some(path) = file else {
        subscriber(&directives, io::stderr).init();
        return Ok(());
    };
    let log = SharedLog(Arc::new(Mutex::new(LogFile::open(path, MAX_FILE_BYTES)?)));
    let for_panics = log.clone();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        for_panics.write_panic(&format!("{panic}\n"));
        default_hook(panic);
    }));
    subscriber(&directives, move || log.clone()).init();
    Ok(())
}

/// A log file that is set aside when full, with the oldest one deleted, so that
/// the log has a largest size on disk.
struct LogFile {
    path: PathBuf,
    max_bytes: u64,
    size: u64,
    files: FileRotate<AppendCount>,
}

impl LogFile {
    fn open(path: &Path, max_bytes: u64) -> io::Result<Self> {
        // `FileRotate` drops everything silently if it cannot open the file, so
        // that is found out here.
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self {
            path: path.to_owned(),
            max_bytes,
            size: file.metadata()?.len(),
            files: rotating(path),
        })
    }
}

/// Rotates only when told to.
fn rotating(path: &Path) -> FileRotate<AppendCount> {
    FileRotate::new(
        path,
        AppendCount::new(OLD_FILES),
        ContentLimit::None,
        Compression::None,
        None,
    )
}

impl Write for LogFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self.size >= self.max_bytes {
            // `FileRotate` remembers which old files exist and panics if one is
            // gone, so it looks again first: a user may have deleted some.
            self.files = rotating(&self.path);
            self.files.rotate()?;
            self.size = 0;
        }
        let written = self.files.write(line)?;
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.files.flush()
    }
}

/// The log file, for writers on any thread.
#[derive(Clone)]
struct SharedLog(Arc<Mutex<LogFile>>);

impl SharedLog {
    fn lock(&self) -> MutexGuard<'_, LogFile> {
        // A panic in one writer must not end logging for all.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For the panic hook, which may run while this thread holds the lock, so
    /// it cannot simply wait for it.
    fn write_panic(&self, text: &str) {
        // Usually another thread is writing a line, which takes no time. The
        // panic may end the process, so it is worth being written before this
        // returns.
        for _ in 0..100 {
            let mut log = match self.0.try_lock() {
                Ok(log) => log,
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    thread::sleep(Duration::from_millis(1));
                    continue;
                }
            };
            let _ = log.write_all(text.as_bytes());
            return;
        }
        // This thread must be the one that holds it, and lets go only once the
        // hook has returned.
        let (mut log, text) = (self.clone(), text.to_owned());
        let writer = thread::Builder::new();
        let _ = writer.spawn(move || log.write_all(text.as_bytes()));
    }
}

impl Write for SharedLog {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        self.lock().write(line)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.lock().flush()
    }
}

/// What [`init`] installs, with explicit `RUST_LOG` directives and output.
pub fn subscriber(
    directives: &str,
    writer: impl for<'w> MakeWriter<'w> + Send + Sync + 'static,
) -> impl Subscriber + Send + Sync {
    let from_env = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .parse_lossy(directives);
    tracing_subscriber::registry().with(layer(from_env, writer))
}

/// An event must pass both filters. Capping inside the `EnvFilter` would not
/// hold: it applies the most specific directive, so `rmcp::transport=trace`
/// from the user would beat a built-in `rmcp=warn`.
fn layer<S>(
    from_env: EnvFilter,
    writer: impl for<'w> MakeWriter<'w> + Send + Sync + 'static,
) -> impl Layer<S>
where
    S: Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    let cap = Targets::new()
        .with_default(LevelFilter::TRACE)
        .with_targets(CAPPED.map(|target| (target, LevelFilter::WARN)));
    tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_filter(from_env.and(cap))
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let name = format!(
                "parrot-log-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let folder = std::env::temp_dir().join(name);
            fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        fn log(&self) -> PathBuf {
            self.0.join("p.log")
        }

        /// Name and content of every file.
        fn files(&self) -> Vec<(String, String)> {
            let mut files: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap())
                .map(|entry| {
                    let content = fs::read_to_string(entry.path()).unwrap();
                    (entry.file_name().into_string().unwrap(), content)
                })
                .collect();
            files.sort();
            files
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Writes numbered lines of 8 bytes.
    fn write_lines(log: &mut LogFile, numbers: std::ops::Range<u32>) {
        for number in numbers {
            log.write_all(format!("line {number:02}\n").as_bytes())
                .unwrap();
        }
    }

    fn named(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files
            .iter()
            .map(|(name, content)| ((*name).to_owned(), (*content).to_owned()))
            .collect()
    }

    #[test]
    fn a_full_log_drops_its_oldest_file_and_cuts_no_line() {
        let folder = Folder::new();
        let mut log = LogFile::open(&folder.log(), 10).unwrap();
        write_lines(&mut log, 0..13);
        let expected = named(&[
            ("p.log", "line 12\n"),
            ("p.log.1", "line 10\nline 11\n"),
            ("p.log.2", "line 08\nline 09\n"),
            ("p.log.3", "line 06\nline 07\n"),
            ("p.log.4", "line 04\nline 05\n"),
        ]);
        assert_eq!(folder.files(), expected);
    }

    #[test]
    fn a_restart_continues_the_files_already_there() {
        let folder = Folder::new();
        write_lines(&mut LogFile::open(&folder.log(), 10).unwrap(), 0..4);
        write_lines(&mut LogFile::open(&folder.log(), 10).unwrap(), 4..5);
        let expected = named(&[
            ("p.log", "line 04\n"),
            ("p.log.1", "line 02\nline 03\n"),
            ("p.log.2", "line 00\nline 01\n"),
        ]);
        assert_eq!(folder.files(), expected);
    }

    #[test]
    fn deleting_files_while_it_runs_does_not_stop_the_log() {
        let folder = Folder::new();
        let mut log = LogFile::open(&folder.log(), 10).unwrap();
        write_lines(&mut log, 0..8);
        fs::remove_file(folder.0.join("p.log.1")).unwrap();
        fs::remove_file(folder.0.join("p.log.2")).unwrap();
        fs::remove_file(folder.log()).unwrap();
        write_lines(&mut log, 8..11);
        let files = folder.files();
        assert_eq!(files[0], ("p.log".to_owned(), "line 10\n".to_owned()));
        assert!(files.len() <= 5, "{files:?}");
    }

    #[test]
    fn a_panic_is_logged_even_while_the_log_is_in_use() {
        let folder = Folder::new();
        let log = LogFile::open(&folder.log(), 1000).unwrap();
        let log = SharedLog(Arc::new(Mutex::new(log)));
        let logged = || fs::read_to_string(folder.log()).unwrap();

        // Another thread is writing.
        let busy = log.clone();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let writer = thread::spawn(move || {
            let _guard = busy.lock();
            locked.send(()).unwrap();
            thread::sleep(Duration::from_millis(20));
        });
        is_locked.recv().unwrap();
        log.write_panic("first\n");
        assert_eq!(logged(), "first\n");
        writer.join().unwrap();

        // This thread is.
        let guard = log.lock();
        log.write_panic("second\n");
        assert_eq!(logged(), "first\n");
        drop(guard);
        for _ in 0..1000 {
            if logged() == "first\nsecond\n" {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("not logged: {:?}", logged());
    }

    #[test]
    fn a_log_that_cannot_be_written_is_an_error() {
        let folder = Folder::new();
        assert!(LogFile::open(&folder.0.join("missing/p.log"), 10).is_err());
    }
}
