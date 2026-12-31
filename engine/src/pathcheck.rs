//! Receiver-side path safety (brief §17.4). This module is the security
//! boundary between an untrusted manifest and the destination filesystem:
//! every entry must survive `validate_rel_path` and `resolve_under_root`
//! before any byte is written.

use serde::{Deserialize, Serialize};

/// Windows reserved device names (case-insensitive, without extension).
const RESERVED_NAMES: &[&str] = &[
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "COM\u{00B9}",
    "COM\u{00B2}",
    "COM\u{00B3}",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
];

/// Maximum manifest entry size policy.
pub const MAX_REL_PATH_COMPONENTS: usize = 128;
/// Per-component and total path length policy (UTF-16 units on Windows).
pub const MAX_COMPONENT_LEN: usize = 255;
pub const MAX_TOTAL_LEN: usize = 8192;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestEntry {
    /// Stable transfer-relative id (sender-assigned, opaque).
    pub id: String,
    /// Relative path as validated components (no separators inside).
    pub rel_path: Vec<String>,
    /// true = directory (no payload), false = regular file.
    pub is_dir: bool,
    pub size: u64,
    /// File modification time (nanoseconds since epoch, best effort).
    pub mtime_ns: i64,
    /// blake3 digest of the full file content (hex, files only).
    pub blake3: String,
}

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("empty path")]
    Empty,
    #[error("path contains traversal component '..'")]
    Traversal,
    #[error("path contains current-directory component '.'")]
    CurrentDir,
    #[error("absolute path is not allowed in manifests")]
    Absolute,
    #[error("UNC path is not allowed in manifests")]
    Unc,
    #[error("drive prefix is not allowed in manifests")]
    DrivePrefix,
    #[error("device path (\\\\?\\ or \\.\\) is not allowed in manifests")]
    DevicePath,
    #[error("alternate data stream syntax is not allowed")]
    AdsSyntax,
    #[error("reserved device name in component: {0}")]
    ReservedName(String),
    #[error("component with trailing dots/spaces: {0}")]
    TrailingDotsOrSpaces(String),
    #[error("component too long: {0}")]
    ComponentTooLong(String),
    #[error("empty component in path")]
    EmptyComponent,
    #[error("too many path components: {0}")]
    TooManyComponents(usize),
    #[error("path too long: {0} > {1}")]
    PathTooLong(usize, usize),
    #[error("invalid control character in component")]
    ControlChar,
}

/// Validate one relative path expressed as components. Windows-oriented
/// rules apply on all platforms (manifests come from Windows peers; dev
/// platforms apply the same rules for parity).
pub fn validate_rel_path(components: &[String]) -> Result<(), PathError> {
    if components.is_empty() {
        return Err(PathError::Empty);
    }
    if components.len() > MAX_REL_PATH_COMPONENTS {
        return Err(PathError::TooManyComponents(components.len()));
    }
    let mut total = 0usize;
    for c in components {
        if c.is_empty() {
            return Err(PathError::EmptyComponent);
        }
        if c == ".." {
            return Err(PathError::Traversal);
        }
        if c == "." {
            return Err(PathError::CurrentDir);
        }
        if c.len() > MAX_COMPONENT_LEN {
            return Err(PathError::ComponentTooLong(short(c)));
        }
        // Absolute / drive prefixes inside a component (e.g. "C:" or "C:\x").
        let lower = c.to_lowercase();
        if lower.len() >= 2 && lower.as_bytes()[1] == b':' {
            return Err(PathError::DrivePrefix);
        }
        if c.starts_with("//") || c.starts_with("\\\\") {
            return Err(PathError::Unc);
        }
        if lower.starts_with("\\\\.\\") || lower.starts_with("\\\\?\\") {
            return Err(PathError::DevicePath);
        }
        // Separators must never appear inside a validated component: the
        // manifest carries components, not paths. Any separator here is an
        // absolute/UNC path attempt (covers "/abs", "a/b", "C:\x", ...).
        if c.contains('\\') || c.contains('/') {
            return Err(PathError::Absolute);
        }
        if c.contains(':') {
            return Err(PathError::DrivePrefix);
        }
        // Alternate data stream syntax.
        if c.contains("::") {
            return Err(PathError::AdsSyntax);
        }
        // Control characters are never legitimate file names here.
        if c.chars().any(|ch| ch.is_control()) {
            return Err(PathError::ControlChar);
        }
        // Reserved DOS device names (with or without extension: CON.txt).
        let stem = c.split('.').next().unwrap_or("").to_uppercase();
        if RESERVED_NAMES.iter().any(|r| *r == stem) {
            return Err(PathError::ReservedName(stem));
        }
        // Trailing dots/spaces are stripped by Windows and enable escapes.
        if c.ends_with('.') || c.ends_with(' ') {
            return Err(PathError::TrailingDotsOrSpaces(short(c)));
        }
        total += c.chars().count() + 1;
    }
    if total > MAX_TOTAL_LEN {
        return Err(PathError::PathTooLong(total, MAX_TOTAL_LEN));
    }
    Ok(())
}

fn short(s: &str) -> String {
    if s.len() > 48 {
        format!("{}…", &s[..48])
    } else {
        s.to_string()
    }
}

/// Resolve validated components under `root` (platform separator). The
/// caller must still refuse reparse points found on disk (store.rs).
#[allow(dead_code)]
pub fn resolve_under_root(root: &std::path::Path, components: &[String]) -> std::path::PathBuf {
    let mut p = root.to_path_buf();
    for c in components {
        p.push(c);
    }
    p
}

/// Case-insensitive conflict detection for a component within a directory.
#[allow(dead_code)]
pub fn case_insensitive_conflict(dir: &std::path::Path, name: &str) -> bool {
    match std::fs::read_dir(dir) {
        Ok(rd) => {
            let want = name.to_lowercase();
            rd.filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().to_lowercase() == want)
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(parts: &[&str]) -> Result<(), PathError> {
        let comps: Vec<String> = parts.iter().map(|s| s.to_string()).collect();
        validate_rel_path(&comps)
    }

    #[test]
    fn accepts_normal_paths() {
        assert!(v(&["docs", "report 2026.pdf"]).is_ok());
        assert!(v(&["音乐", "歌名.mp3"]).is_ok());
        assert!(v(&["a.b.c"]).is_ok());
        assert!(v(&["deep"]).is_ok());
    }

    #[test]
    fn rejects_traversal_and_absolute() {
        assert!(v(&[".."]).is_err());
        assert!(v(&["docs", "..", "etc"]).is_err());
        assert!(v(&["."]).is_err());
        assert!(v(&["C:", "Windows"]).is_err());
        assert!(v(&["C:\\Windows"]).is_err());
        assert!(v(&["\\\\server\\share"]).is_err());
        assert!(v(&["\\\\?\\C:\\x"]).is_err());
        assert!(v(&["/abs"]).is_err());
    }

    #[test]
    fn rejects_ads_reserved_and_trailing() {
        assert!(v(&["file.txt:stream"]).is_err());
        assert!(v(&["file.txt::hidden"]).is_err());
        assert!(v(&["CON"]).is_err());
        assert!(v(&["con.txt"]).is_err());
        assert!(v(&["NUL"]).is_err());
        assert!(v(&["name."]).is_err());
        assert!(v(&["name "]).is_err());
    }

    #[test]
    fn rejects_empty_and_long() {
        assert!(v(&[""]).is_err());
        assert!(v(&["a", ""]).is_err());
        let long = "x".repeat(300);
        assert!(validate_rel_path(&[long]).is_err());
        let many: Vec<String> = (0..MAX_REL_PATH_COMPONENTS + 1)
            .map(|_| "a".to_string())
            .collect();
        assert!(validate_rel_path(&many).is_err());
    }

    #[test]
    fn containment_is_under_root() {
        let root = std::path::Path::new("/dest");
        let p = resolve_under_root(root, &["a".to_string(), "b.txt".to_string()]);
        assert_eq!(p, std::path::Path::new("/dest/a/b.txt"));
    }

    #[test]
    fn conflict_detection_case_insensitive() {
        let dir = std::env::temp_dir().join(format!("rusbt-conflict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Report.TXT"), b"x").unwrap();
        assert!(case_insensitive_conflict(&dir, "report.txt"));
        assert!(!case_insensitive_conflict(&dir, "other.txt"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
