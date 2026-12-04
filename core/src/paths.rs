//! Where Hearsmith keeps its files.

use std::path::PathBuf;

/// `%APPDATA%\Hearsmith` on Windows, `$XDG_CONFIG_HOME/hearsmith` (or
/// `~/.config/hearsmith`) elsewhere. Used for `config.toml` and `journal.toml`.
pub fn data_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Hearsmith");
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("hearsmith");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".config").join("hearsmith")
}

pub fn config_file() -> PathBuf {
    data_dir().join("config.toml")
}

pub fn journal_file() -> PathBuf {
    data_dir().join("journal.toml")
}

/// Writes `contents` to `path` atomically (temporary file + rename), so a
/// crash never leaves a half-written settings file behind.
pub fn write_atomic(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}
