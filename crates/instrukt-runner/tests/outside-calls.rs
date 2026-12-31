//! Owner-level integration tests for runner's outside-call count persistence,
//! 7-day pruning, lock-free standing query, and once-per-window allowance
//! anomaly notification (`project/instrukt/spec/domain/runner`, Outside call count).

use std::error::Error;
use std::os::unix::fs::PermissionsExt as _;

use instrukt_core::config::{Configuration, Env, GLOBAL_SCHEMA_VERSION};
use instrukt_core::home::{Home, Opening};
use instrukt_core::interfaces::OutsideCallsStanding as _;
use instrukt_outside::{AllowanceMark, CallBucket, MeterSnapshot};
use instrukt_runner::outside_calls::{Standing, notify_nearing_allowances, record_handover};
use jiff::Timestamp;

type TestResult = Result<(), Box<dyn Error>>;

fn ts(text: &str) -> Result<Timestamp, Box<dyn Error>> {
    Ok(text.parse()?)
}

fn temp_home() -> Result<(tempfile::TempDir, Home), Box<dyn Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Write);
    instrukt_core::fsx::create_dir_all(home.state_dir())?;
    Ok((dir, home))
}

#[test]
fn handover_merges_multi_process_batches_prunes_older_than_seven_days_and_queries_standing()
-> TestResult {
    let (_dir, home) = temp_home()?;
    let now = ts("2026-12-08T14:30:00Z")?;

    // First process hands over an old (>7d) bucket, a 5h-ago bucket, and a current-hour bucket.
    record_handover(
        &home,
        MeterSnapshot {
            counts: vec![
                CallBucket {
                    hour_utc: "2026-11-30T00:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.ci".into(),
                    charged: true,
                    count: 99,
                },
                CallBucket {
                    hour_utc: "2026-12-08T09:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.reflection".into(),
                    charged: true,
                    count: 4,
                },
                CallBucket {
                    hour_utc: "2026-12-08T14:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.ci".into(),
                    charged: true,
                    count: 3,
                },
                CallBucket {
                    hour_utc: "2026-12-08T14:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.ci".into(),
                    charged: false,
                    count: 5,
                },
            ],
            allowances: vec![AllowanceMark {
                service: "github".into(),
                scope: "https://api.github.com".into(),
                resource: "core".into(),
                reset_at: "2026-11-30T01:00:00Z".into(),
                limit_total: 5000,
                remaining: 100,
                trigger_caller: "runner.ci".into(),
                marked_at: "2026-11-30T00:50:00Z".into(),
            }],
        },
        now,
    );

    // Second process adds to the exact same current-hour bucket (must add, not overwrite).
    record_handover(
        &home,
        MeterSnapshot {
            counts: vec![CallBucket {
                hour_utc: "2026-12-08T14:00:00Z".into(),
                service: "github".into(),
                scope: "https://api.github.com".into(),
                resource: "core".into(),
                caller: "runner.ci".into(),
                charged: true,
                count: 6,
            }],
            allowances: vec![],
        },
        now,
    );

    // Lock-free standing sees merged counts and excludes the pruned >7d row and ended mark.
    let report = Standing.standing(&home, now)?;
    assert!(report.nearing_allowances.is_empty());
    assert_eq!(report.services.len(), 1);
    let gh = &report.services[0];
    assert_eq!(gh.service, "github");
    assert_eq!(gh.scope, "https://api.github.com");
    assert_eq!(gh.last_hour_charged, 9);
    assert_eq!(gh.last_hour_uncharged, 5);
    assert_eq!(gh.last_24h_charged, 13);
    assert_eq!(gh.last_24h_uncharged, 5);
    assert_eq!(gh.top_callers[0].caller, "runner.ci");
    assert_eq!(gh.top_callers[0].charged, 9);
    assert_eq!(gh.top_callers[0].uncharged, 5);
    assert_eq!(gh.top_callers[1].caller, "runner.reflection");
    assert_eq!(gh.top_callers[1].charged, 4);

    // Verify >7d row was actually pruned from SQLite.
    let db = instrukt_core::state_db::StateRead::open(&home)?
        .ok_or("expected state database to exist after handover")?;
    let old_rows: i64 = db.conn().query_row(
        "SELECT count(*) FROM outside_call_counts WHERE hour_utc = '2026-11-30T00:00:00Z'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(old_rows, 0);
    Ok(())
}

#[test]
fn nearing_allowance_notifies_once_per_window_and_notifies_again_in_next_window() -> TestResult {
    let (dir, home) = temp_home()?;
    let log_file = dir.path().join("notify.log");
    let script = dir.path().join("notify.sh");
    instrukt_core::fsx::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"{}\"\n",
            log_file.display()
        )
        .as_bytes(),
    )?;
    instrukt_core::fsx::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;

    let global_yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  notify: \"{}\"\n",
        script.display()
    );
    instrukt_core::fsx::write(home.global_config(), global_yaml.as_bytes())?;
    let config = Configuration::load_global(&home)?;
    let env = Env::default();

    let t1 = ts("2026-12-08T14:40:00Z")?;
    let reset1 = "2026-12-08T15:00:00Z";
    record_handover(
        &home,
        MeterSnapshot {
            counts: vec![CallBucket {
                hour_utc: "2026-12-08T14:00:00Z".into(),
                service: "github".into(),
                scope: "https://api.github.com".into(),
                resource: "core".into(),
                caller: "runner.ci".into(),
                charged: true,
                count: 4200,
            }],
            allowances: vec![AllowanceMark {
                service: "github".into(),
                scope: "https://api.github.com".into(),
                resource: "core".into(),
                reset_at: reset1.into(),
                limit_total: 5000,
                remaining: 800,
                trigger_caller: "runner.ci".into(),
                marked_at: t1.to_string(),
            }],
        },
        t1,
    );

    // First wake notifies once.
    notify_nearing_allowances(&home, &config, &env, None, t1);
    let lines: Vec<String> = std::fs::read_to_string(&log_file)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines.len(), 1);
    insta::assert_snapshot!(
        lines[0],
        @"outside-allowance:github:https://api.github.com/core remaining=800/5000 trigger=runner.ci reset=2026-12-08T15:00:00Z top=[runner.ci=4200]"
    );

    // Lower remaining in the SAME window updates remaining but preserves `notified_at` -> NO second notification.
    let t2 = ts("2026-12-08T14:45:00Z")?;
    record_handover(
        &home,
        MeterSnapshot {
            counts: vec![],
            allowances: vec![AllowanceMark {
                service: "github".into(),
                scope: "https://api.github.com".into(),
                resource: "core".into(),
                reset_at: reset1.into(),
                limit_total: 5000,
                remaining: 500,
                trigger_caller: "runner.reflection".into(),
                marked_at: t2.to_string(),
            }],
        },
        t2,
    );
    notify_nearing_allowances(&home, &config, &env, None, t2);
    let after_same_window: Vec<String> = std::fs::read_to_string(&log_file)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(after_same_window.len(), 1);
    let standing = Standing.standing(&home, t2)?;
    assert_eq!(standing.nearing_allowances[0].remaining, 500);
    assert!(standing.nearing_allowances[0].notified_at.is_some());

    // A NEW allowance window (`reset2`) notifies once again.
    let t3 = ts("2026-12-08T15:40:00Z")?;
    let reset2 = "2026-12-08T16:00:00Z";
    record_handover(
        &home,
        MeterSnapshot {
            counts: vec![],
            allowances: vec![AllowanceMark {
                service: "github".into(),
                scope: "https://api.github.com".into(),
                resource: "core".into(),
                reset_at: reset2.into(),
                limit_total: 5000,
                remaining: 900,
                trigger_caller: "runner.ci".into(),
                marked_at: t3.to_string(),
            }],
        },
        t3,
    );
    notify_nearing_allowances(&home, &config, &env, None, t3);
    let after_next_window: Vec<String> = std::fs::read_to_string(&log_file)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(after_next_window.len(), 2);
    Ok(())
}

fn backup_config(endpoint: &str) -> Result<instrukt_core::config::BackupConfig, Box<dyn Error>> {
    let identity = age::pq::Identity::generate();
    Ok(instrukt_core::config::BackupConfig {
        endpoint: url::Url::parse(endpoint)?,
        region: "auto".into(),
        bucket: "test-bucket".into(),
        access_key_id: instrukt_core::config::SecretValue::new("AKIA_MOCK_KEY".into()),
        secret_access_key: instrukt_core::config::SecretValue::new("SECRET_MOCK_VAL".into()),
        age_recipient: instrukt_core::config::AgeRecipient::from(identity.to_public()),
        prefix: Some("hosts".into()),
        keep: std::num::NonZeroU32::new(2).ok_or("non-zero keep")?,
        time: instrukt_core::config::BackupTime::default(),
    })
}

#[test]
fn s3_meter_skips_pre_wire_connect_refusal() -> TestResult {
    let probe = std::net::TcpListener::bind("127.0.0.1:0")?;
    let closed_port = probe.local_addr()?.port();
    drop(probe);

    let cfg = backup_config(&format!("http://127.0.0.1:{closed_port}"))?;
    let meter = instrukt_outside::CallMeter::new();
    let storage =
        instrukt_runner::backup::S3Storage::with_meter(&cfg, meter.clone(), "backup.list");

    assert!(storage.head_object("missing-key").is_err());
    let snapshot = meter.drain();
    assert!(
        snapshot.counts.is_empty(),
        "connect refusal must record 0 calls, got: {:?}",
        snapshot.counts
    );
    Ok(())
}

#[test]
fn s3_meter_counts_post_send_connection_drop_after_request_reaches_wire() -> TestResult {
    use std::io::Read as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let accepted = Arc::new(AtomicUsize::new(0));
    let accepted_server = Arc::clone(&accepted);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_server = Arc::clone(&stop);
    let drop_thread = std::thread::spawn(move || {
        loop {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_server.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            accepted_server.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });

    let cfg = backup_config(&format!("http://{addr}"))?;
    let meter = instrukt_outside::CallMeter::new();
    let storage =
        instrukt_runner::backup::S3Storage::with_meter(&cfg, meter.clone(), "backup.list");

    assert!(storage.head_object("missing-key").is_err());
    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = drop_thread.join();

    let attempts = accepted.load(Ordering::SeqCst) as u64;
    assert!(
        attempts >= 2,
        "AWS standard retry must issue multiple wire attempts, got {attempts}"
    );
    let snapshot = meter.drain();
    let total: u64 = snapshot
        .counts
        .iter()
        .filter(|b| b.charged)
        .map(|b| b.count)
        .sum();
    assert_eq!(
        total, attempts,
        "every post-send attempt must be counted once (expected {attempts}, got {total}): {:?}",
        snapshot.counts
    );
    Ok(())
}

#[test]
fn s3_meter_counts_wire_response() -> TestResult {
    use std::io::{Read as _, Write as _};

    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });

    let cfg = backup_config(&format!("http://{addr}"))?;
    let meter = instrukt_outside::CallMeter::new();
    let storage =
        instrukt_runner::backup::S3Storage::with_meter(&cfg, meter.clone(), "backup.list");

    // 404 from S3 is still a real HTTP wire response and counts once.
    assert!(storage.head_object("absent").is_err());
    let _ = server.join();
    let snapshot = meter.drain();
    let total: u64 = snapshot
        .counts
        .iter()
        .filter(|b| b.charged)
        .map(|b| b.count)
        .sum();
    assert_eq!(total, 1, "expected 1 wire call, got: {:?}", snapshot.counts);
    Ok(())
}

#[test]
fn mcp_pre_wire_connect_refusal_records_zero_calls() -> TestResult {
    let probe = std::net::TcpListener::bind("127.0.0.1:0")?;
    let closed_port = probe.local_addr()?.port();
    drop(probe);

    let meter = instrukt_outside::CallMeter::new();
    let url = format!("http://127.0.0.1:{closed_port}/mcp");
    let outcome = instrukt_runner::mcp::list_tools(&instrukt_runner::mcp::Target {
        name: "unreachable-mcp",
        url: &url,
        authorization: None,
        meter: Some(&meter),
        caller: "mcp.list-tools",
    });
    assert!(outcome.is_err());
    let snapshot = meter.drain();
    assert!(
        snapshot.counts.is_empty(),
        "connect refusal must record 0 calls, got: {:?}",
        snapshot.counts
    );
    Ok(())
}
