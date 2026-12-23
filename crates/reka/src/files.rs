//! Where files live, and how they are written.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use reka_core::config::{is_old_default, with_theme, DEFAULT_TOML};
use reka_core::theme::Theme;
use reka_core::Config;

fn env_dir(name: &str) -> io::Result<PathBuf> {
    match std::env::var_os(name) {
        Some(dir) if !dir.is_empty() => Ok(dir.into()),
        _ => Err(io::Error::new(io::ErrorKind::NotFound, format!("%{name}% is not set"))),
    }
}

/// `%USERPROFILE%\.config\reka\config.toml`, unless `REKA_CONFIG` says otherwise.
pub fn config_path() -> io::Result<PathBuf> {
    if let Ok(path) = env_dir("REKA_CONFIG") {
        return Ok(path);
    }
    Ok(env_dir("USERPROFILE")?.join(".config").join("reka").join("config.toml"))
}

/// `%LOCALAPPDATA%\reka`, for the log and the recovery file.
pub fn data_dir() -> io::Result<PathBuf> {
    let dir = env_dir("LOCALAPPDATA")?.join("reka");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Reads the configuration, writing the default one first if there is none, or if the
/// file is the default one of an older version.
pub fn load_config(path: &Path) -> Result<Config, String> {
    let fail = |e: io::Error| format!("{}: {e}", path.display());
    let mut text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(fail)?;
            }
            std::fs::write(path, DEFAULT_TOML).map_err(fail)?;
            DEFAULT_TOML.to_owned()
        }
        Err(e) => return Err(fail(e)),
    };
    if is_old_default(&text) {
        log::info!("the configuration file was never changed: updating it");
        // Failing only means that the new options are not listed there.
        if let Err(e) = write_atomically(path, DEFAULT_TOML.as_bytes()) {
            log::warn!("could not update it: {e}");
        }
        text = DEFAULT_TOML.to_owned();
    }
    // Notepad may add a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Config::parse(text).map_err(|e| format!("{}:\n{e}", path.display()))
}

/// Changes the theme in the file, and nothing else.
pub fn set_theme(path: &Path, theme: Theme) -> Result<(), String> {
    let fail = |e: io::Error| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(path).map_err(fail)?;
    let new = with_theme(&text, theme)?;
    if new == text {
        return Ok(());
    }
    // The file may be a link to another one, that people keep with their other settings.
    let target = std::fs::canonicalize(path).map_err(fail)?;
    write_atomically(&target, new.as_bytes()).map_err(fail)
}

/// Replaces a file in one step, so that readers never see half of it.
pub fn write_atomically(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut temporary = OsString::from(path);
    temporary.push(".tmp");
    std::fs::write(&temporary, content)?;
    std::fs::rename(&temporary, path)
}

/// Changes whenever the file does.
pub type Stamp = Option<(SystemTime, u64)>;

pub fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}
