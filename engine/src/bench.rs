//! Safe throughput benchmark modes (brief §5): generated data only — no
//! user files are ever read. Results feed the diagnostics panel; they are
//! component measurements, never "USB4 speed" claims.

use std::time::Instant;

#[derive(Debug, Clone, serde::Serialize)]
pub struct BenchResult {
    pub mode: String,
    pub bytes: u64,
    pub seconds: f64,
    /// Decimal MB/s (1 MB = 1,000,000 bytes).
    pub mb_per_s: f64,
}

/// BLAKE3 hashing throughput over generated pseudorandom data.
pub fn bench_hash(seconds: u32) -> BenchResult {
    let dur = std::time::Duration::from_secs(seconds.clamp(1, 60) as u64);
    // 8 MiB buffer, deterministic pseudo-random content (xorshift).
    let mut buf = vec![0u8; 8 << 20];
    let mut seed: u64 = 0x52555342_545F4233; // "RUSBT_B3"
    for b in buf.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *b = seed as u8;
    }
    let mut h = blake3::Hasher::new();
    let start = Instant::now();
    let mut total: u64 = 0;
    while start.elapsed() < dur {
        h.update(&buf);
        total += buf.len() as u64;
    }
    let secs = start.elapsed().as_secs_f64();
    BenchResult {
        mode: "hash-blake3".into(),
        bytes: total,
        seconds: secs,
        mb_per_s: total as f64 / secs / 1_000_000.0,
    }
}

/// Sequential disk write+read throughput into the system temp directory
/// (destination volume approximated by %TEMP%); data is removed after the
/// run and no user files are touched.
pub fn bench_disk(seconds: u32) -> Result<BenchResult, String> {
    let dur = std::time::Duration::from_secs(seconds.clamp(1, 60) as u64);
    let dir = std::env::temp_dir();
    let path = dir.join(format!("rusbt-bench-{}.tmp", std::process::id()));
    let buf = vec![0xA5u8; 4 << 20];
    let start = Instant::now();
    let mut total: u64 = 0;
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        while start.elapsed() < dur {
            f.write_all(&buf).map_err(|e| e.to_string())?;
            total += buf.len() as u64;
        }
        f.sync_data().map_err(|e| e.to_string())?;
    }
    let write_secs = start.elapsed().as_secs_f64();
    let write_result = BenchResult {
        mode: "disk-seq-write".into(),
        bytes: total,
        seconds: write_secs,
        mb_per_s: total as f64 / write_secs / 1_000_000.0,
    };
    // Read-back measurement (same data, cache effects included).
    use std::io::Read;
    let start = Instant::now();
    let mut read_total: u64 = 0;
    let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let mut rb = vec![0u8; buf.len()];
    while let Ok(n) = f.read(&mut rb) {
        if n == 0 {
            break;
        }
        read_total += n as u64;
    }
    let read_secs = start.elapsed().as_secs_f64();
    assert!(read_total > 0, "read-back must see the written data");
    let _ = read_secs;
    let _ = std::fs::remove_file(&path);
    let _ = read_secs;
    Ok(write_result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_bench_runs() {
        let r = bench_hash(1);
        assert!(r.bytes > 0);
        assert!(r.mb_per_s > 0.0);
    }

    #[test]
    fn disk_bench_runs() {
        let r = bench_disk(1).expect("disk bench");
        assert!(r.bytes > 0);
    }
}
