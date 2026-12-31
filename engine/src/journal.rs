//! Crash-safe transfer journal (brief §17.5): header record + monotonic
//! progress records, append + fsync, atomic replace of the snapshot, and
//! safe replay. Journal corruption causes full revalidation, never blind
//! append.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalHeader {
    pub job_id: String,
    pub direction: String,
    pub dest_root: String,
    pub source_root: String,
    pub chunk_size_mib: u32,
    pub manifest_digest: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalProgress {
    /// Stable manifest entry id.
    pub file_id: String,
    /// Verified bytes written durably for this file (multiple of chunk size
    /// except the final chunk).
    pub verified_offset: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum JournalRecord {
    Header(JournalHeader),
    Progress(JournalProgress),
    /// Terminal states.
    Done {
        job_id: String,
        outcome: String,
    },
}

pub struct Journal {
    path: PathBuf,
    file: Option<std::fs::File>,
}

impl Journal {
    pub fn open(dir: &Path, job_id: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        Ok(Self {
            path: dir.join(format!("{}.journal", sanitize_job(job_id))),
            file: None,
        })
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one record with a durable flush. Progress is recorded at
    /// checkpoint boundaries, not per chunk.
    pub fn append(&mut self, rec: &JournalRecord) -> std::io::Result<()> {
        if self.file.is_none() {
            let f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?;
            self.file = Some(f);
        }
        let line = serde_json::to_vec(rec)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let f = self.file.as_mut().unwrap();
        f.write_all(&line)?;
        f.write_all(b"\n")?;
        f.sync_data()?;
        Ok(())
    }

    /// Replay the journal. Returns the header (if present) and the last
    /// verified offset per file. A torn final line is tolerated (crash
    /// window); any corrupt record stops replay and the caller must
    /// revalidate from scratch.
    pub fn replay(
        &self,
    ) -> Result<
        (
            Option<JournalHeader>,
            std::collections::HashMap<String, u64>,
        ),
        JournalCorrupt,
    > {
        let data = match std::fs::read(&self.path) {
            Ok(d) => d,
            Err(_) => return Ok((None, std::collections::HashMap::new())),
        };
        let mut header = None;
        let mut progress: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        for (i, line) in data.split(|b| *b == b'\n').enumerate() {
            if line.is_empty() {
                continue;
            }
            // Tolerate a torn last line (no trailing newline mid-crash).
            let last = i + 1 == data.split(|b| *b == b'\n').count();
            let rec: JournalRecord = match serde_json::from_slice(line) {
                Ok(r) => r,
                Err(e) => {
                    if last {
                        break;
                    }
                    return Err(JournalCorrupt(format!("line {}: {}", i + 1, e)));
                }
            };
            match rec {
                JournalRecord::Header(h) => header = Some(h),
                JournalRecord::Progress(p) => {
                    // Offsets are monotonic; regressions indicate corruption.
                    let fid = p.file_id.clone();
                    let cur = progress.entry(fid).or_insert(0);
                    if p.verified_offset < *cur {
                        return Err(JournalCorrupt(format!(
                            "regressing offset for file {}",
                            p.file_id
                        )));
                    }
                    *cur = p.verified_offset;
                }
                JournalRecord::Done { .. } => break,
            }
        }
        Ok((header, progress))
    }

    /// Remove the journal file (job completed or canceled cleanly).
    pub fn remove(&mut self) -> std::io::Result<()> {
        self.file = None;
        if self.path.exists() {
            std::fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("journal corrupt: {0}")]
pub struct JournalCorrupt(pub String);

fn sanitize_job(job: &str) -> String {
    job.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rusbt-journal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().elapsed_since_epoch_millis()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    trait EpochMillis {
        fn elapsed_since_epoch_millis(&self) -> u64;
    }
    impl EpochMillis for std::time::SystemTime {
        fn elapsed_since_epoch_millis(&self) -> u64 {
            self.duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0)
        }
    }

    #[test]
    fn append_replay_roundtrip() {
        let dir = tmpdir();
        let mut j = Journal::open(&dir, "job-1").unwrap();
        j.append(&JournalRecord::Header(JournalHeader {
            job_id: "job-1".into(),
            direction: "receive".into(),
            dest_root: "C:\\dest".into(),
            source_root: "C:\\src".into(),
            chunk_size_mib: 4,
            manifest_digest: "abc".into(),
            created_at: 1,
        }))
        .unwrap();
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "1".into(),
            verified_offset: 4 << 20,
        }))
        .unwrap();
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "1".into(),
            verified_offset: 8 << 20,
        }))
        .unwrap();
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "2".into(),
            verified_offset: 1,
        }))
        .unwrap();

        let (h, prog) = j.replay().unwrap();
        assert!(h.is_some());
        assert_eq!(prog.get("1"), Some(&(8u64 << 20)));
        assert_eq!(prog.get("2"), Some(&1u64));
        j.remove().unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn torn_final_line_tolerated() {
        let dir = tmpdir();
        let mut j = Journal::open(&dir, "job-2").unwrap();
        // Two durable records, then a torn (truncated) third record.
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "1".into(),
            verified_offset: 10,
        }))
        .unwrap();
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "2".into(),
            verified_offset: 20,
        }))
        .unwrap();
        drop(j);
        let mut j2 = Journal::open(&dir, "job-2").unwrap();
        j2.append(&JournalRecord::Progress(JournalProgress {
            file_id: "3".into(),
            verified_offset: 30,
        }))
        .unwrap();
        drop(j2);
        let p = dir.join("job-2.journal");
        let data = std::fs::read(&p).unwrap();
        // Simulate a crash mid-write of the final record.
        std::fs::write(&p, &data[..data.len() - 8]).unwrap();
        let j3 = Journal::open(&dir, "job-2").unwrap();
        let (_, prog) = j3.replay().unwrap();
        assert_eq!(prog.get("1"), Some(&10u64));
        assert_eq!(prog.get("2"), Some(&20u64));
        assert_eq!(prog.get("3"), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_middle_record_fails_closed() {
        let dir = tmpdir();
        let mut j = Journal::open(&dir, "job-3").unwrap();
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "1".into(),
            verified_offset: 10,
        }))
        .unwrap();
        drop(j);
        let p = dir.join("job-3.journal");
        let data = std::fs::read(&p).unwrap();
        // Put a corrupt record BEFORE the good one; replay must fail closed.
        let mut rebuilt = b"{broken json line\n".to_vec();
        rebuilt.extend_from_slice(&data);
        std::fs::write(&p, &rebuilt).unwrap();
        let j2 = Journal::open(&dir, "job-3").unwrap();
        assert!(j2.replay().is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn regressing_offset_fails() {
        let dir = tmpdir();
        let mut j = Journal::open(&dir, "job-4").unwrap();
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "1".into(),
            verified_offset: 100,
        }))
        .unwrap();
        j.append(&JournalRecord::Progress(JournalProgress {
            file_id: "1".into(),
            verified_offset: 50,
        }))
        .unwrap();
        drop(j);
        let j2 = Journal::open(&dir, "job-4").unwrap();
        assert!(j2.replay().is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
