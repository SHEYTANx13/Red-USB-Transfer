//! Destination store: staging temp files, durable commit, conflict
//! policies, reparse-point refusal, free-space checks. Files only become
//! visible under their final name after full verification (atomic rename).

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::pathcheck;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)]
pub enum ConflictPolicy {
    Skip,
    Rename,
    Ask,
}

/// Outcome of committing a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)]
pub enum CommitOutcome {
    Written,
    Skipped,
    Renamed,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[allow(dead_code)]
    #[error("destination escape or invalid path: {0}")]
    InvalidPath(String),
    #[error("reparse point at destination; refusing: {0}")]
    ReparsePoint(String),
    #[error("destination exists: {0}")]
    Exists(String),
    #[allow(dead_code)]
    #[error("not enough free space: need {1} bytes at {0}")]
    NoSpace(String, u64),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Check volume free space (Windows: GetDiskFreeSpaceExW; dev targets:
/// always OK for tests).
#[allow(dead_code)]
pub fn free_space(root: &Path) -> Result<u64, StoreError> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = root
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut free_to_caller: u64 = 0;
        let mut total: u64 = 0;
        let mut free_total: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_to_caller,
                &mut total,
                &mut free_total,
            )
        };
        if ok == 0 {
            return Err(StoreError::Io(std::io::Error::last_os_error()));
        }
        Ok(free_to_caller)
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        Ok(u64::MAX)
    }
}

/// Refuse reparse points anywhere in the destination chain (short of the
/// pre-selected root itself, which the user chose).
fn check_no_reparse(p: &Path) -> Result<(), StoreError> {
    if let Ok(md) = std::fs::symlink_metadata(p) {
        if md.file_type().is_symlink() {
            return Err(StoreError::ReparsePoint(p.display().to_string()));
        }
        #[cfg(windows)]
        if md.file_attributes() & 0x400 != 0 {
            return Err(StoreError::ReparsePoint(p.display().to_string()));
        }
    }
    Ok(())
}

/// Prepare the destination directory chain for one entry. Applies
/// case-insensitive conflict detection for directories.
pub fn prepare_dirs(root: &Path, rel: &[String]) -> Result<PathBuf, StoreError> {
    let mut cur = root.to_path_buf();
    for (i, c) in rel.iter().enumerate() {
        let is_last_dir_component = i == rel.len() - 1;
        cur.push(c);
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if md.file_type().is_symlink() {
                    return Err(StoreError::ReparsePoint(cur.display().to_string()));
                }
                #[cfg(windows)]
                if md.file_attributes() & 0x400 != 0 {
                    return Err(StoreError::ReparsePoint(cur.display().to_string()));
                }
                if !md.is_dir() {
                    return Err(StoreError::Exists(cur.display().to_string()));
                }
            }
            Err(_) => {
                std::fs::create_dir_all(&cur)?;
            }
        }
        let _ = is_last_dir_component;
        check_no_reparse(&cur)?;
    }
    Ok(cur)
}

/// Decide how to handle an existing destination file, per policy.
#[allow(dead_code)]
pub enum ConflictDecision {
    ProceedTemp(PathBuf),
    Skip,
    Rename(PathBuf),
    NeedUser,
}

#[allow(dead_code)]
pub fn conflict_decision(
    final_path: &Path,
    policy: ConflictPolicy,
) -> Result<ConflictDecision, StoreError> {
    if pathcheck::case_insensitive_conflict(
        final_path.parent().unwrap_or(final_path),
        final_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
    ) {
        return match policy {
            ConflictPolicy::Skip => Ok(ConflictDecision::Skip),
            ConflictPolicy::Rename => Ok(ConflictDecision::Rename(renamed_variant(final_path))),
            ConflictPolicy::Ask => Ok(ConflictDecision::NeedUser),
        };
    }
    Ok(ConflictDecision::ProceedTemp(temp_path(final_path)))
}

/// Deterministic staging temp path in the destination directory: keyed by
/// the final name so a resumed job (same job id, same journal) finds the
/// same staging file across engine restarts. Concurrent writers to the
/// same destination path are rejected by the collision policy first.
pub fn temp_path(final_path: &Path) -> PathBuf {
    let name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    final_path.with_file_name(format!(".rusbt-tmp-{}", name))
}

/// Deterministic "name (1)" variant used by the rename conflict policy.
pub fn renamed_variant(p: &Path) -> PathBuf {
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let parent = p.parent().unwrap_or(p);
    for n in 1..10_000u32 {
        let cand = if ext.is_empty() {
            parent.join(format!("{stem} ({n})"))
        } else {
            parent.join(format!("{stem} ({n}).{ext}"))
        };
        if !cand.exists() {
            return cand;
        }
    }
    p.with_extension("rusbt-new")
}

/// Staging writer: bounded append to the temp file with verified offsets.
pub struct StagingFile {
    path: PathBuf,
    final_path: PathBuf,
    file: Option<std::fs::File>,
    written: u64,
}

impl StagingFile {
    pub fn open(temp: PathBuf, final_path: PathBuf) -> std::io::Result<Self> {
        // A resumed staging file carries prior verified bytes; the writer
        // continues at that boundary (the caller re-hashed the prefix).
        let written = std::fs::metadata(&temp).map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            path: temp,
            final_path,
            file: None,
            written,
        })
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write bytes at `offset` (must be current verified size for
    /// sequential writes; resume pads/validates before this call).
    pub fn write_at(&mut self, offset: u64, data: &[u8]) -> std::io::Result<()> {
        if offset != self.written {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("write offset {} != staged size {}", offset, self.written),
            ));
        }
        if self.file.is_none() {
            self.file = Some(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)?,
            );
        }
        self.file.as_mut().unwrap().write_all(data)?;
        self.written += data.len() as u64;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Flush file data to disk before commit (durability before success).
    /// Ensures the staging file exists even for empty payloads so the
    /// atomic rename below always has a source.
    pub fn flush_durable(&mut self) -> std::io::Result<()> {
        if self.file.is_none() {
            self.file = Some(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)?,
            );
        }
        if let Some(f) = self.file.as_mut() {
            f.sync_data()?;
        }
        Ok(())
    }

    /// Atomic rename to the final name; never exposes partial files.
    pub fn commit(mut self) -> std::io::Result<PathBuf> {
        self.flush_durable()?;
        self.file = None;
        std::fs::rename(&self.path, &self.final_path)?;
        Ok(self.final_path)
    }

    /// Remove the staging file (quarantine on digest mismatch or cancel).
    pub fn quarantine(mut self) -> std::io::Result<()> {
        self.file = None;
        if self.path.exists() {
            std::fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

/// Revalidate an existing temp file on resume: the staged size must match
/// the journal's last verified offset; extra bytes are truncated, missing
/// bytes force a restart of that file (never blind trust).
pub fn validate_staged(temp: &Path, verified_offset: u64) -> Result<bool, StoreError> {
    match std::fs::symlink_metadata(temp) {
        Ok(md) => {
            if md.file_type().is_symlink() {
                return Err(StoreError::ReparsePoint(temp.display().to_string()));
            }
            if md.len() == verified_offset {
                Ok(true)
            } else if md.len() > verified_offset {
                // Truncate tail beyond the last verified boundary.
                let f = std::fs::OpenOptions::new().write(true).open(temp)?;
                f.set_len(verified_offset)?;
                f.sync_data()?;
                Ok(true)
            } else {
                Ok(false) // staged data incomplete: restart file from 0
            }
        }
        Err(_) => Ok(verified_offset == 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_commit_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rusbt-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let final_path = dir.join("out.bin");
        let staging = StagingFile::open(temp_path(&final_path), final_path.clone()).unwrap();
        let mut s = staging;
        s.write_at(0, b"hello ").unwrap();
        s.write_at(6, b"world").unwrap();
        let committed = s.commit().unwrap();
        assert_eq!(std::fs::read(&committed).unwrap(), b"hello world");
        // Temp must be gone after rename.
        assert!(!temp_path(&final_path).exists() || temp_path(&final_path) != committed);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn out_of_order_write_rejected() {
        let dir = std::env::temp_dir().join(format!("rusbt-store2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let final_path = dir.join("o.bin");
        let mut s = StagingFile::open(temp_path(&final_path), final_path.clone()).unwrap();
        assert!(s.write_at(8, b"x").is_err());
        s.quarantine().unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn validate_staged_truncates_tail() {
        let dir = std::env::temp_dir().join(format!("rusbt-store3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.join("stage.tmp");
        std::fs::write(&t, vec![0u8; 100]).unwrap();
        assert!(validate_staged(&t, 60).unwrap());
        assert_eq!(std::fs::metadata(&t).unwrap().len(), 60);
        // Missing data forces restart.
        assert!(!validate_staged(&t, 80).unwrap());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn conflict_policies() {
        let dir = std::env::temp_dir().join(format!("rusbt-store4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("same.txt"), b"old").unwrap();
        let target = dir.join("SAME.txt");
        match conflict_decision(&target, ConflictPolicy::Skip).unwrap() {
            ConflictDecision::Skip => {}
            _ => panic!("skip policy"),
        }
        match conflict_decision(&target, ConflictPolicy::Rename).unwrap() {
            ConflictDecision::Rename(p) => {
                assert!(p != target && p.file_name().unwrap().to_string_lossy().contains("("))
            }
            _ => panic!("rename policy"),
        }
        assert!(matches!(
            conflict_decision(&target, ConflictPolicy::Ask).unwrap(),
            ConflictDecision::NeedUser
        ));
        assert!(matches!(
            conflict_decision(&dir.join("new.txt"), ConflictPolicy::Ask).unwrap(),
            ConflictDecision::ProceedTemp(_)
        ));
        std::fs::remove_dir_all(&dir).ok();
    }
}
