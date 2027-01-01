//! rusbt-engine: the RUSBT transfer engine (Rust). Runs as a supervised
//! child of the Go/Wails application; control traffic flows over the
//! local user-scoped endpoint, transfer bytes flow over the USB4NET
//! socket. This binary never touches user files except through explicit
//! transfer jobs.

mod bench;
mod certutil;
mod control;
mod discovery;
mod identity;
mod ipc;
mod journal;
mod manifest;
mod pathcheck;
mod pipeline;
mod protocol;
mod scheduler;
mod selftest;
mod server;
mod session;
mod state;
mod store;
mod transport;

use std::sync::Arc;

use state::EngineState;

const CONTROL_PROTOCOL: i64 = ipc::PROTOCOL_VERSION;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut pipe: Option<String> = None;
    let mut log_dir: Option<String> = None;
    let mut bench_mode: Option<String> = None;
    let mut bench_seconds: u32 = 5;
    let mut loopback_selftest = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pipe" => pipe = args.next(),
            "--log-dir" => log_dir = args.next(),
            "--benchmark" => bench_mode = args.next(),
            "--benchmark-seconds" => {
                bench_seconds = args.next().and_then(|v| v.parse().ok()).unwrap_or(5);
            }
            "--selftest-loopback" => loopback_selftest = true,
            "--version" => {
                println!(
                    "rusbt-engine {} (control protocol {})",
                    env!("CARGO_PKG_VERSION"),
                    CONTROL_PROTOCOL
                );
                return;
            }
            "--help" => {
                println!("rusbt-engine [--pipe NAME] [--log-dir DIR] [--benchmark hash|disk] [--benchmark-seconds N] [--selftest-loopback] [--version]");
                return;
            }
            other => {
                eprintln!("unknown argument {other:?}; try --help");
                std::process::exit(2);
            }
        }
    }

    init_logging(log_dir.as_deref());

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(8)
        .build()
        .expect("tokio runtime");

    if loopback_selftest {
        let report = rt.block_on(selftest::run_loopback_selftest());
        println!("{report}");
        return;
    }

    if let Some(mode) = bench_mode {
        let secs = bench_seconds;
        let result = rt.block_on(async move {
            match mode.as_str() {
                "hash" => {
                    let r = tokio::task::spawn_blocking(move || bench::bench_hash(secs))
                        .await
                        .unwrap();
                    serde_json::to_string(&r).unwrap()
                }
                "disk" => match tokio::task::spawn_blocking(move || bench::bench_disk(secs))
                    .await
                    .unwrap()
                {
                    Ok(r) => serde_json::to_string(&r).unwrap(),
                    Err(e) => {
                        eprintln!("disk benchmark failed: {e}");
                        std::process::exit(3);
                    }
                },
                other => {
                    eprintln!("unknown benchmark mode {other:?} (hash|disk)");
                    std::process::exit(2);
                }
            }
        });
        println!("{result}");
        return;
    }

    let pipe_path = pipe.unwrap_or_else(|| {
        eprintln!("--pipe is required for supervised operation (or use --selftest-loopback / --benchmark)");
        std::process::exit(2);
    });

    rt.block_on(async move {
        let st = Arc::new(EngineState::new());
        if let Some(dir) = log_dir.as_deref() {
            // Journals persist next to the engine's own logs so interrupted
            // receives can resume across engine restarts (update plan §7.2).
            let _ = st
                .set_journal_dir(std::path::Path::new(dir).join("journals"))
                .await;
        }
        tracing::info!("engine starting",);
        if let Err(e) = server::serve_control(&pipe_path, st).await {
            tracing::error!(%e, "control server failed");
            std::process::exit(1);
        }
    });
}

/// Structured JSON logs to <log-dir>/rust-engine/, falling back to stderr.
fn init_logging(log_dir: Option<&str>) {
    use tracing_subscriber::prelude::*;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    let inner: Box<dyn std::io::Write + Send> = log_dir
        .and_then(|dir| {
            let dir = std::path::Path::new(dir).join("rust-engine");
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join(format!("engine-{}.log", std::process::id()));
            let f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()?;
            Some(Box::new(f) as Box<dyn std::io::Write + Send>)
        })
        .unwrap_or_else(|| Box::new(std::io::stderr()));

    let writer = std::sync::Mutex::new(std::io::BufWriter::new(inner));
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().json().with_writer(writer))
        .with(filter)
        .init();
}
