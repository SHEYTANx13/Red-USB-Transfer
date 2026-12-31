//! Sender-side manifest building: explicit user-selected roots are walked
//! without following reparse points; entries carry stable ids and content
//! digests. Paths in the manifest are validated components only.

use std::path::{Path, PathBuf};

use crate::pathcheck::{validate_rel_path, ManifestEntry, PathError};

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("source root does not exist")]
    RootMissing,
    #[error("unsupported reparse point/symlink encountered: {0}")]
    ReparsePoint(String),
    #[error("path validation failed for {0}: {1}")]
    InvalidPath(String, #[source] PathError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Walk `root`, producing manifest entries for regular files and
/// directories. Symlinks/junctions/reparse points are rejected with an
/// actionable error (brief §17.4: safe MVP default; never followed).
pub fn build_manifest(
    root: &Path,
    _chunk_size_mib: u32,
) -> Result<(Vec<ManifestEntry>, u64, usize), ManifestError> {
    if !root.exists() {
        return Err(ManifestError::RootMissing);
    }
    let mut entries: Vec<ManifestEntry> = Vec::new();
    let mut next_id: u64 = 1;
    let mut total_bytes: u64 = 0;
    walk(root, root, &mut next_id, &mut entries, &mut total_bytes, 0)?;
    let file_count = entries.iter().filter(|e| !e.is_dir).count();
    Ok((entries, total_bytes, file_count))
}

fn walk(
    root: &Path,
    dir: &Path,
    next_id: &mut u64,
    entries: &mut Vec<ManifestEntry>,
    total: &mut u64,
    depth: usize,
) -> Result<(), ManifestError> {
    if depth > 64 {
        // Structural loop guard on top of reparse refusal.
        return Ok(());
    }
    let rd = std::fs::read_dir(dir)?;
    let mut children: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    children.sort();
    for child in children {
        let md = std::fs::symlink_metadata(&child)?;
        if md.file_type().is_symlink() {
            return Err(ManifestError::ReparsePoint(child.display().to_string()));
        }
        #[cfg(windows)]
        {
            // Junction/reparse points: FILE_ATTRIBUTE_REPARSE_POINT.
            if md.file_attributes() & 0x400 != 0 {
                return Err(ManifestError::ReparsePoint(child.display().to_string()));
            }
        }
        let rel = match child.strip_prefix(root) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let comps: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect();
        if comps.is_empty() {
            continue; // the root itself
        }
        validate_rel_path(&comps)
            .map_err(|e| ManifestError::InvalidPath(child.display().to_string(), e))?;
        if md.is_dir() {
            entries.push(ManifestEntry {
                id: (*next_id).to_string(),
                rel_path: comps,
                is_dir: true,
                size: 0,
                mtime_ns: file_mtime_ns(&md),
                blake3: String::new(),
            });
            *next_id += 1;
            walk(root, &child, next_id, entries, total, depth + 1)?;
        } else if md.is_file() {
            let digest = hash_file(&child, md.len())?;
            *total += md.len();
            entries.push(ManifestEntry {
                id: (*next_id).to_string(),
                rel_path: comps,
                is_dir: false,
                size: md.len(),
                mtime_ns: file_mtime_ns(&md),
                blake3: digest,
            });
            *next_id += 1;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn file_mtime_ns(md: &std::fs::Metadata) -> i64 {
    use std::os::windows::fs::MetadataExt;
    // last_write_time is 100ns ticks since Windows epoch.
    let ticks = md.last_write_time();
    let unix_ns = (ticks as i64 - 116_444_736_000_000_000) * 100;
    unix_ns
}

#[cfg(not(windows))]
fn file_mtime_ns(md: &std::fs::Metadata) -> i64 {
    if let Ok(t) = md.modified() {
        if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
            return d.as_nanos() as i64;
        }
    }
    0
}

/// Streaming BLAKE3 over the file; a digest is computed once per manifest
/// build and verified again on resume (mutation detection).
pub fn hash_file(path: &Path, len: u64) -> Result<String, ManifestError> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20]; // 1 MiB read buffer (manifest build only)
    let mut remaining = len;
    while remaining > 0 {
        let want = std::cmp::min(buf.len() as u64, remaining) as usize;
        let n = f.read(&mut buf[..want])?;
        if n == 0 {
            return Err(ManifestError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "file shortened during hashing",
            )));
        }
        h.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(h.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pathcheck::MAX_REL_PATH_COMPONENTS;

    #[test]
    fn manifests_regular_tree() {
        let dir = std::env::temp_dir().join(format!("rusbt-manifest-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.bin"), vec![1u8; 4096]).unwrap();
        std::fs::write(dir.join("sub").join("b.txt"), b"hello").unwrap();
        std::fs::create_dir_all(dir.join("emptydir")).unwrap();

        let (entries, total, files) = build_manifest(&dir, 4).unwrap();
        assert_eq!(files, 2);
        assert_eq!(total, 4096 + 5);
        let names: Vec<Vec<String>> = entries.iter().map(|e| e.rel_path.clone()).collect();
        assert!(names.contains(&vec!["a.bin".to_string()]));
        assert!(names.contains(&vec!["sub".to_string(), "b.txt".to_string()]));
        assert!(entries
            .iter()
            .any(|e| e.is_dir && e.rel_path == vec!["emptydir".to_string()]));
        let a = entries
            .iter()
            .find(|e| e.rel_path == vec!["a.bin".to_string()])
            .unwrap();
        assert_eq!(a.size, 4096);
        assert_eq!(a.blake3.len(), 64);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn symlink_rejected() {
        let dir = std::env::temp_dir().join(format!("rusbt-manifest-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("real.txt"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("real.txt"), dir.join("link.txt")).unwrap();
        #[cfg(not(unix))]
        std::fs::write(dir.join("link.txt"), b"x").unwrap();
        match build_manifest(&dir, 4) {
            Err(ManifestError::ReparsePoint(_)) => {}
            #[cfg(not(unix))]
            Ok(_) => {} // non-unix dev targets may not support symlinks here
            other => panic!("unexpected: {:?}", other.map(|e| e.1)),
        }
        std::fs::remove_dir_all(&dir).ok();
        let _ = MAX_REL_PATH_COMPONENTS;
    }

    #[test]
    fn unicode_names_supported() {
        let dir = std::env::temp_dir().join(format!("rusbt-manifest-uni-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Résumé 📄.txt"), b"uni").unwrap();
        let (entries, _, _) = build_manifest(&dir, 4).unwrap();
        assert!(entries
            .iter()
            .any(|e| e.rel_path == vec!["Résumé 📄.txt".to_string()]));
        std::fs::remove_dir_all(&dir).ok();
    }
}
