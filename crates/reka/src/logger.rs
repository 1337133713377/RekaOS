//! Log file: `%LOCALAPPDATA%\reka\reka.log`, with the previous run in `reka.old.log`.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use log::{Level, LevelFilter, Log, Metadata, Record};

struct FileLogger {
    file: Mutex<File>,
    start: Instant,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "{:>10.3} {:<5} {}\n",
            self.start.elapsed().as_secs_f64(),
            record.level(),
            record.args()
        );
        if let Ok(mut file) = self.file.lock() {
            // Nothing sensible can be done about a full disk.
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

/// `REKA_LOG` may be set to `debug` or any other `log` level.
pub fn init(dir: &Path) -> io::Result<()> {
    let path = dir.join("reka.log");
    if path.exists() {
        let _ = std::fs::rename(&path, dir.join("reka.old.log"));
    }
    let logger = FileLogger { file: Mutex::new(File::create(path)?), start: Instant::now() };
    let level = std::env::var("REKA_LOG").ok().and_then(|l| l.parse::<LevelFilter>().ok());
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(level.unwrap_or(Level::Info.to_level_filter()));
    }
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    Ok(())
}
