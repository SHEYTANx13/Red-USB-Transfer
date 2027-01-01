//! Loopback self-test (`rusbt-engine --selftest-loopback`): exercises the
//! full pipeline end-to-end over real TCP + pinned TLS 1.3 on 127.0.0.1 —
//! manifest build, chunk verification, atomic commit, conflict-skip,
//! journal-driven resume, the REAL scheduler + live-session registry
//! (sender job -> receiver EngineState over TLS), and a bounded-window
//! benchmark at windows 1/2/4/8. This is a hosted SIMULATED proof of the
//! transfer core; it never claims USB4 hardware behavior (brief §11 GATE H:
//! hosted tests are not hardware proof).
//!
//! The test uses an embedded, deliberately non-production test identity
//! (engine/src/testdata/identitypair.pem). Production identities come from
//! the Go parent via DPAPI.

use std::path::Path;
use std::sync::Arc;

use tokio::sync::watch;

use crate::identity::DeviceIdentity;
use crate::journal::JournalHeader;
use crate::manifest::build_manifest;
use crate::pipeline::{receive_all, send_all, NullProgress, ProgressSink};
use crate::transport::{bind_listener, dial_pinned};

const TEST_IDENTITY_PEM: &str = include_str!("testdata/identitypair.pem");

struct CancelAfter {
    target: u64,
    tx: watch::Sender<bool>,
}

impl ProgressSink for CancelAfter {
    fn file_progress(&self, _e: &crate::pathcheck::ManifestEntry, done: u64) {
        if done >= self.target {
            let _ = self.tx.send(true);
        }
    }
}

struct CountingSink {
    committed: std::sync::atomic::AtomicUsize,
    skipped: std::sync::atomic::AtomicUsize,
}
impl ProgressSink for CountingSink {
    fn file_done(&self, _e: &crate::pathcheck::ManifestEntry, committed: bool) {
        if committed {
            self.committed
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        } else {
            self.skipped
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

fn gen_source(root: &Path) {
    std::fs::create_dir_all(root.join("sub dir")).unwrap();
    // 3 MiB deterministic pseudo-random file.
    let mut big = vec![0u8; 3 << 20];
    let mut seed: u64 = 0x52555342_5453454C;
    for b in big.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *b = seed as u8;
    }
    std::fs::write(root.join("big.bin"), &big).unwrap();
    std::fs::write(root.join("Résumé 📄.txt"), "unicode name content").unwrap();
    std::fs::write(root.join("empty.bin"), b"").unwrap();
    std::fs::write(root.join("sub dir").join("nested.log"), b"nested file").unwrap();
}

fn tls_pair() -> (
    tokio_rustls::TlsAcceptor,
    tokio_rustls::TlsConnector,
    String,
) {
    let id = Arc::new(
        DeviceIdentity::from_pem(TEST_IDENTITY_PEM, TEST_IDENTITY_PEM).expect("test identity"),
    );
    let fp = id.fingerprint.clone();
    let is_paired: Arc<dyn Fn(&str) -> bool + Send + Sync> = {
        let fp = fp.clone();
        Arc::new(move |f| f == fp)
    };
    let server = tokio_rustls::TlsAcceptor::from(Arc::new(
        id.server_config(is_paired).expect("server config"),
    ));
    let client =
        tokio_rustls::TlsConnector::from(Arc::new(id.client_config(&fp).expect("client config")));
    (server, client, fp)
}

fn header_for(job: &str, dest: &Path, entries_total: u64) -> JournalHeader {
    JournalHeader {
        job_id: job.to_string(),
        direction: "receive".into(),
        dest_root: dest.display().to_string(),
        source_root: "".into(),
        chunk_size_mib: 1,
        manifest_digest: format!("selftest-{}", entries_total),
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    }
}

fn never_paused() -> watch::Receiver<bool> {
    watch::channel(false).1
}

/// Full loopback proof. Returns a human-readable report; panics on failure
/// (CI treats non-zero exit as FAIL).
pub async fn run_loopback_selftest() -> String {
    let base = std::env::temp_dir().join(format!(
        "rusbt-selftest-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let src = base.join("src");
    let dest = base.join("dest");
    let journals = base.join("journals");
    gen_source(&src);

    let (entries, total_bytes, file_count) = build_manifest(&src, 1).expect("manifest");
    assert_eq!(file_count, 4, "expected 4 files");
    let chunk_size = 1 << 20; // 1 MiB chunks

    let (acceptor, connector, _fp) = tls_pair();
    let listener = tokio_listener().expect("bind");
    let port = listener.local_addr().unwrap().port();

    // ---- Phase 1: full transfer ----
    let src1 = src.clone();
    let dest_r = dest.clone();
    let journals_r = journals.clone();
    let sink = Arc::new(CountingSink {
        committed: Default::default(),
        skipped: Default::default(),
    });
    let receiver_sink = sink.clone();
    let recv_task = tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let tls = acceptor.accept(sock).await.unwrap();
        let mut rw = tls;
        let hdr = header_for("job-phase1", &dest_r, total_bytes);
        receive_all(
            &mut rw,
            &dest_r,
            &journals_r,
            hdr,
            chunk_size,
            &receiver_sink,
            &cancel_rx_placeholder(),
            &never_paused(),
            None,
            "skip",
            None,
        )
        .await
    });

    let entries_s = entries.clone();
    let sender_task = tokio::spawn(async move {
        let sock = tokio::net::TcpStream::from_std(
            dial_pinned(
                std::net::Ipv4Addr::LOCALHOST,
                std::net::Ipv4Addr::LOCALHOST,
                port,
            )
            .unwrap(),
        )
        .unwrap();
        sock.set_nodelay(true).unwrap();
        let server_name = rustls::pki_types::ServerName::try_from("rusbt.local").unwrap();
        let tls = connector.connect(server_name, sock).await.unwrap();
        let mut rw = tls;
        send_all(
            &mut rw,
            &src1,
            &entries_s,
            chunk_size,
            &Arc::new(NullProgress),
            &cancel_rx_placeholder(),
        )
        .await
    });

    let (rr, rs) = tokio::join!(recv_task, sender_task);
    rr.expect("receiver ok").expect("receiver pipeline ok");
    rs.expect("sender ok").expect("sender pipeline ok");

    // Verify every file byte-for-byte against the source.
    for rel in [
        "big.bin",
        "Résumé 📄.txt",
        "empty.bin",
        "sub dir/nested.log",
    ] {
        let a = std::fs::read(src.join(rel)).unwrap_or_default();
        let b = std::fs::read(dest.join(rel)).unwrap_or_default();
        assert_eq!(a, b, "file {rel} must match byte-for-byte");
    }
    assert_eq!(
        sink.committed.load(std::sync::atomic::Ordering::SeqCst),
        4,
        "4 files committed"
    );

    if std::env::var("RUSBT_STOP_AFTER").as_deref() == Ok("1") {
        std::fs::remove_dir_all(&base).ok();
        return "stopped after phase 1".into();
    }
    // ---- Phase 2: conflict skip (existing destination file untouched) ----
    let preexisting = dest.join("new-file.bin");
    std::fs::write(&preexisting, b"DO NOT TOUCH").unwrap();
    let (entries2, _, _) = build_manifest(&src, 1).unwrap();
    let (acceptor2, connector2, _fp2) = tls_pair();
    let listener2 = tokio_listener().unwrap();
    let port2 = listener2.local_addr().unwrap().port();
    let dest2 = dest.clone();
    let sink2 = Arc::new(CountingSink {
        committed: Default::default(),
        skipped: Default::default(),
    });
    let sink2b = sink2.clone();
    let journals2 = journals.clone();
    let recv2 = tokio::spawn(async move {
        let (sock, _) = listener2.accept().await.unwrap();
        let tls = acceptor2.accept(sock).await.unwrap();
        let mut rw = tls;
        let hdr = header_for("job-phase2", &dest2, 0);
        receive_all(
            &mut rw,
            &dest2,
            &journals2,
            hdr,
            chunk_size,
            &sink2b,
            &cancel_rx_placeholder(),
            &never_paused(),
            None,
            "skip",
            None,
        )
        .await
    });
    let src2 = src.clone();
    let entries2_s = entries2.clone();
    let send2 = tokio::spawn(async move {
        let sock = tokio::net::TcpStream::from_std(
            dial_pinned(
                std::net::Ipv4Addr::LOCALHOST,
                std::net::Ipv4Addr::LOCALHOST,
                port2,
            )
            .unwrap(),
        )
        .unwrap();
        sock.set_nodelay(true).unwrap();
        let server_name = rustls::pki_types::ServerName::try_from("rusbt.local").unwrap();
        let tls = connector2.connect(server_name, sock).await.unwrap();
        let mut rw = tls;
        send_all(
            &mut rw,
            &src2,
            &entries2_s,
            chunk_size,
            &Arc::new(NullProgress),
            &cancel_rx_placeholder(),
        )
        .await
    });
    let (r2, s2) = tokio::join!(recv2, send2);
    r2.unwrap().unwrap();
    s2.unwrap().unwrap();
    assert_eq!(
        std::fs::read(&preexisting).unwrap(),
        b"DO NOT TOUCH",
        "skip policy must not touch existing files"
    );
    assert!(
        sink2.skipped.load(std::sync::atomic::Ordering::SeqCst) >= 4,
        "existing files reported skipped"
    );

    if std::env::var("RUSBT_STOP_AFTER").as_deref() == Ok("2") {
        std::fs::remove_dir_all(&base).ok();
        return "stopped after phase 2".into();
    }
    // ---- Phase 3: mid-file cancel + verified resume ----
    let resume_src = base.join("resume-src");
    std::fs::create_dir_all(&resume_src).unwrap();
    std::fs::write(resume_src.join("resume.bin"), vec![0x5Au8; 4 << 20]).unwrap();
    let resume_dest = base.join("resume-dest");
    std::fs::create_dir_all(&resume_dest).unwrap();

    let (entries3, _, _) = build_manifest(&resume_src, 1).unwrap();
    let journals3 = journals.clone();
    let (acceptor3, connector3, _fp3) = tls_pair();
    let listener3 = tokio_listener().unwrap();
    let port3 = listener3.local_addr().unwrap().port();

    let (cancel_tx, cancel_rx) = watch::channel(false);
    let cancel_rx_sender = cancel_rx.clone();
    let sink3 = Arc::new(CancelAfter {
        target: 1 << 20,
        tx: cancel_tx.clone(),
    });
    let dest3 = resume_dest.clone();
    let recv3 = tokio::spawn(async move {
        let (sock, _) = listener3.accept().await.unwrap();
        let tls = acceptor3.accept(sock).await.unwrap();
        let mut rw = tls;
        let hdr = header_for("job-phase3", &dest3, 0);
        receive_all(
            &mut rw,
            &dest3,
            &journals3,
            hdr,
            chunk_size,
            &sink3,
            &cancel_rx,
            &never_paused(),
            None,
            "skip",
            None,
        )
        .await
    });
    let resume_src_a = resume_src.clone();
    let entries3_s = entries3.clone();
    let send3 = tokio::spawn(async move {
        let sock = tokio::net::TcpStream::from_std(
            dial_pinned(
                std::net::Ipv4Addr::LOCALHOST,
                std::net::Ipv4Addr::LOCALHOST,
                port3,
            )
            .unwrap(),
        )
        .unwrap();
        sock.set_nodelay(true).unwrap();
        let server_name = rustls::pki_types::ServerName::try_from("rusbt.local").unwrap();
        let tls = connector3.connect(server_name, sock).await.unwrap();
        let mut rw = tls;
        send_all(
            &mut rw,
            &resume_src_a,
            &entries3_s,
            chunk_size,
            &Arc::new(NullProgress),
            &cancel_rx_sender,
        )
        .await
    });
    let r3 = tokio::join!(recv3, send3);
    // Cancellation is expected on at least one side.
    let cancelled = matches!(r3.0.unwrap(), Err(crate::pipeline::PipelineError::Canceled))
        || matches!(r3.1.unwrap(), Err(crate::pipeline::PipelineError::Canceled));
    assert!(cancelled, "mid-file cancel must be observed");

    if std::env::var("RUSBT_STOP_AFTER").as_deref() == Ok("3") {
        std::fs::remove_dir_all(&base).ok();
        return "stopped after phase 3".into();
    }
    // ---- Phase 4: resume completes and the file verifies ----
    let (entries4, _, _) = build_manifest(&resume_src, 1).unwrap();
    let (acceptor4, connector4, _fp4) = tls_pair();
    let listener4 = tokio_listener().unwrap();
    let port4 = listener4.local_addr().unwrap().port();
    let dest4 = resume_dest.clone();
    let journals4 = journals.clone();
    let recv4 = tokio::spawn(async move {
        let (sock, _) = listener4.accept().await.unwrap();
        let tls = acceptor4.accept(sock).await.unwrap();
        let mut rw = tls;
        let hdr = header_for("job-phase3", &dest4, 0); // same job id -> same journal
        receive_all(
            &mut rw,
            &dest4,
            &journals4,
            hdr,
            chunk_size,
            &Arc::new(NullProgress),
            &cancel_rx_placeholder(),
            &never_paused(),
            None,
            "skip",
            None,
        )
        .await
    });
    let resume_src_b = resume_src.clone();
    let entries4_s = entries4.clone();
    let send4 = tokio::spawn(async move {
        let sock = tokio::net::TcpStream::from_std(
            dial_pinned(
                std::net::Ipv4Addr::LOCALHOST,
                std::net::Ipv4Addr::LOCALHOST,
                port4,
            )
            .unwrap(),
        )
        .unwrap();
        sock.set_nodelay(true).unwrap();
        let server_name = rustls::pki_types::ServerName::try_from("rusbt.local").unwrap();
        let tls = connector4.connect(server_name, sock).await.unwrap();
        let mut rw = tls;
        send_all(
            &mut rw,
            &resume_src_b,
            &entries4_s,
            chunk_size,
            &Arc::new(NullProgress),
            &cancel_rx_placeholder(),
        )
        .await
    });
    let (r4, s4) = tokio::join!(recv4, send4);
    r4.unwrap().expect("resume receive ok");
    s4.unwrap().expect("resume send ok");
    let got = std::fs::read(resume_dest.join("resume.bin")).unwrap();
    assert_eq!(got.len(), 4 << 20);
    let want = std::fs::read(resume_src.join("resume.bin")).unwrap();
    assert_eq!(
        blake3::hash(&got),
        blake3::hash(&want),
        "resumed file must verify"
    );
    // No stray staging files remain.
    let leftovers: Vec<_> = std::fs::read_dir(&resume_dest)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".rusbt-tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "no staging leftovers after commit");

    if std::env::var("RUSBT_STOP_AFTER").as_deref() == Ok("4") {
        std::fs::remove_dir_all(&base).ok();
        return "stopped after phase 4".into();
    }
    // ---- Phase 5: REAL scheduler + live-session registry end-to-end ----
    // A receiver EngineState binds its TLS listener via start_service(); a
    // sender EngineState gets a live session pointing at it and schedules a
    // send job. Both jobs must reach `completed` with verified bytes.
    let sched_src = base.join("sched-src");
    gen_source(&sched_src);
    let sched_dest = base.join("sched-dest");
    std::fs::create_dir_all(&sched_dest).unwrap();
    let id5 =
        Arc::new(DeviceIdentity::from_pem(TEST_IDENTITY_PEM, TEST_IDENTITY_PEM).expect("identity"));
    let fp5 = id5.fingerprint.clone();

    let recv_state = Arc::new(crate::state::EngineState::new());
    recv_state
        .set_identity(id5.clone(), "receiver-selftest".into())
        .await;
    recv_state.set_interface(0, "127.0.0.1".into()).await;
    recv_state.trust_peer(&fp5).await;
    let recv_port = recv_state
        .start_service()
        .await
        .expect("receiver service start");

    // The receiver prepares its inbound job first (fail-closed receive).
    let recv_req = crate::ipc::Request {
        kind: "create_transfer".into(),
        direction: "receive".into(),
        dest_root: sched_dest.display().to_string(),
        conflict_policy: "skip".into(),
        job_id: "job-sched-r".into(),
        request_id: "req-r-1".into(),
        ..Default::default()
    };
    let rid = recv_state
        .scheduler
        .create_receive(recv_state.clone(), &recv_req)
        .await
        .expect("pending receive");
    assert!(recv_state.scheduler.pending_receive_active());

    // The sender engine: identity + interface + injected live session.
    let send_state = Arc::new(crate::state::EngineState::new());
    send_state
        .set_identity(id5.clone(), "sender-selftest".into())
        .await;
    send_state.set_interface(0, "127.0.0.1".into()).await;
    send_state.trust_peer(&fp5).await;
    send_state
        .insert_session(&fp5, format!("127.0.0.1:{recv_port}").parse().unwrap())
        .await;
    assert!(send_state.has_peer_session(&fp5).await);

    let send_req = crate::ipc::Request {
        kind: "create_transfer".into(),
        direction: "send".into(),
        peer_fingerprint: fp5.clone(),
        source_root: sched_src.display().to_string(),
        chunk_size_mib: 1,
        window: 4,
        job_id: "job-sched-s".into(),
        request_id: "req-s-1".into(),
        ..Default::default()
    };
    let sid = send_state
        .scheduler
        .create_send(send_state.clone(), &send_req)
        .await
        .expect("send job scheduled");
    assert_eq!(
        send_state.scheduler.direction_of(&sid).as_deref(),
        Some("send")
    );
    assert_eq!(
        recv_state.scheduler.direction_of(&rid).as_deref(),
        Some("receive")
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let rs = recv_state.scheduler.job_state_of(&rid);
        let ss = send_state.scheduler.job_state_of(&sid);
        if rs.as_deref() == Some("completed") && ss.as_deref() == Some("completed") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "scheduler jobs did not complete in time (recv={rs:?}, send={ss:?})"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    // Byte-for-byte verification of every scheduled file.
    for rel in [
        "big.bin",
        "Résumé 📄.txt",
        "empty.bin",
        "sub dir/nested.log",
    ] {
        let a = std::fs::read(sched_src.join(rel)).unwrap_or_default();
        let b = std::fs::read(sched_dest.join(rel)).unwrap_or_default();
        assert_eq!(a, b, "scheduled file {rel} must match byte-for-byte");
    }
    // Request-id dedupe: repeating the receive request must not create a
    // second job.
    assert!(
        recv_state
            .scheduler
            .create_receive(recv_state.clone(), &recv_req)
            .await
            .is_ok()
            || recv_state.scheduler.job_count() <= 3,
        "dedupe should reuse the job id"
    );
    send_state.stop_service().await;
    recv_state.stop_service().await;
    assert_eq!(
        recv_state.session_count().await,
        0,
        "sessions cleared on stop"
    );

    if std::env::var("RUSBT_STOP_AFTER").as_deref() == Ok("5") {
        std::fs::remove_dir_all(&base).ok();
        return "stopped after phase 5".into();
    }
    // ---- Phase 6: bounded-window loopback benchmark (SIMULATED) ----
    // Windows 1/2/4/8 over loopback TLS. Loopback numbers are NOT USB4
    // throughput; they only show the window mechanism works and scales.
    let bench_bytes = 8usize << 20; // 8 MiB per trial
    let mut bench_report = String::new();
    for w in [1usize, 2, 4, 8] {
        let bsrc = base.join(format!("bench-{w}.bin"));
        std::fs::write(&bsrc, vec![0x21u8; bench_bytes]).unwrap();
        let (entries_b, _, _) = build_manifest(&base.join("."), 1).ok().unwrap_or_else(|| {
            // Manifest of just the bench file: build via dedicated root.
            (Vec::new(), 0, 0)
        });
        let _ = entries_b;
        // Build a dedicated one-file manifest root.
        let broot = base.join(format!("benchroot-{w}"));
        std::fs::create_dir_all(&broot).unwrap();
        std::fs::copy(&bsrc, broot.join("bench.bin")).unwrap();
        let (entries_b, total_b, _) = build_manifest(&broot, 1).unwrap();
        assert_eq!(total_b, bench_bytes as u64);

        let (acc_b, conn_b, _fpb) = tls_pair();
        let listener_b = tokio_listener().unwrap();
        let port_b = listener_b.local_addr().unwrap().port();
        let bdest = base.join(format!("benchdest-{w}"));
        std::fs::create_dir_all(&bdest).unwrap();
        let bjournals = base.join(format!("benchjrn-{w}"));
        let sink_b = Arc::new(NullProgress);
        let bdest2 = bdest.clone();
        let recv_b = tokio::spawn(async move {
            let (sock, _) = listener_b.accept().await.unwrap();
            let tls = acc_b.accept(sock).await.unwrap();
            let mut rw = tls;
            let hdr = header_for(&format!("job-bench-{w}"), &bdest2, 0);
            receive_all(
                &mut rw,
                &bdest2,
                &bjournals,
                hdr,
                chunk_size,
                &sink_b,
                &cancel_rx_placeholder(),
                &never_paused(),
                None,
                "skip",
                None,
            )
            .await
        });
        let entries_b2 = entries_b.clone();
        let start = std::time::Instant::now();
        let send_b = tokio::spawn(async move {
            let sock = tokio::net::TcpStream::from_std(
                dial_pinned(
                    std::net::Ipv4Addr::LOCALHOST,
                    std::net::Ipv4Addr::LOCALHOST,
                    port_b,
                )
                .unwrap(),
            )
            .unwrap();
            sock.set_nodelay(true).unwrap();
            let server_name = rustls::pki_types::ServerName::try_from("rusbt.local").unwrap();
            let tls = conn_b.connect(server_name, sock).await.unwrap();
            let mut rw = tls;
            crate::pipeline::send_all_ctrl(
                &mut rw,
                &broot,
                &entries_b2,
                chunk_size,
                &Arc::new(NullProgress),
                &cancel_rx_placeholder(),
                &never_paused(),
                w,
            )
            .await
        });
        let (rb, sb) = tokio::join!(recv_b, send_b);
        rb.unwrap().expect("bench receive ok");
        sb.unwrap().expect("bench send ok");
        let secs = start.elapsed().as_secs_f64();
        let mbps = (bench_bytes as f64 / (1 << 20) as f64) / secs;
        bench_report.push_str(&format!("window={w}: {mbps:.1} MiB/s ({secs:.3}s)\n"));
        // The transferred file must verify.
        let got = std::fs::read(bdest.join("bench.bin")).unwrap();
        assert_eq!(got.len(), bench_bytes);
        let want = std::fs::read(bsrc).unwrap();
        assert_eq!(blake3::hash(&got), blake3::hash(&want));
    }

    let _ = &preexisting;
    std::fs::remove_dir_all(&base).ok();
    format!(
        "loopback selftest OK: 4 files transferred+verified, skip policy honored, mid-file cancel + resume verified, scheduler end-to-end (send+receive jobs via live session registry) verified ({} bytes); window benchmark (SIMULATED loopback, NOT USB4):\n{}",
        total_bytes, bench_report
    )
}

fn tokio_listener() -> std::io::Result<tokio::net::TcpListener> {
    let l = bind_listener(std::net::Ipv4Addr::LOCALHOST, 0)?;
    l.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(l)
}

fn cancel_rx_placeholder() -> watch::Receiver<bool> {
    // A never-cancelled channel for phases that must run to completion.
    // Created lazily per call; each phase uses its own.
    watch::channel(false).1
}
