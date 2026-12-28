//! Provider-neutral message attachments and voice-message transcription through
//! the real `instrukt` binary, fake Slack stand-in, loopback transcription
//! endpoint, and fake T3 host.

use std::path::Path;

use crate::common::clock::OperatorClock;
use crate::fixtures::conversing::{Company, TranscriptionStub, patch_global, wait};
use crate::fixtures::slack::Person;
use instrukt_company::conversations::ConnectionState;
use instrukt_company::conversations::{NOTICE, TURN_AWAY, UNAVAILABLE};
use instrukt_core::state_db::rusqlite::Connection;
use serde_json::json;

fn collect_files(root: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

// spec: project/instrukt/spec/feature/company/message-attachments UC-MA1
#[test]
fn voice_messages_are_transcribed_redelivered_and_never_leaked()
-> Result<(), Box<dyn std::error::Error>> {
    let mut c = Company::new("");
    let now: jiff::Timestamp = "2026-11-20T12:00:00Z".parse()?;
    let mut clock = OperatorClock::on(&mut c.env, &now.to_string());

    let stub = TranscriptionStub::start();
    let api_key = "stt-super-secret-token";
    stub.expect_bearer(Some(api_key));
    stub.expect_model("whisper-1");
    let here = c.env.path("");
    c.env
        .instrukt(&here)
        .args(["secrets", "set", "STT_API_KEY"])
        .write_stdin(api_key)
        .assert()
        .success();
    patch_global(
        &c.env,
        &format!(
            "llm: {{transcription: {{url: '{}', model: 'whisper-1', api_key: '${{STT_API_KEY}}', timeout: 15}}}}",
            stub.base_url()
        ),
    );

    // Host audio payloads on FakeSlack.
    for (id, mime, payload) in [
        (
            "F_OFFLINE",
            "audio/mp4",
            b"FAKE-AUDIO-BYTES-OFFLINE".as_slice(),
        ),
        ("F_CHAN", "audio/mp4", b"FAKE-AUDIO-BYTES-CHAN".as_slice()),
        ("F_CLIP1", "audio/mp4", b"FAKE-AUDIO-BYTES-CLIP1".as_slice()),
        ("F_CLIP2", "audio/ogg", b"FAKE-AUDIO-BYTES-CLIP2".as_slice()),
        (
            "F_STRANGER",
            "audio/mp4",
            b"FAKE-AUDIO-BYTES-STRANGER".as_slice(),
        ),
        ("F_RETRY", "audio/mp4", b"FAKE-AUDIO-BYTES-RETRY".as_slice()),
        ("F_HUGE", "audio/mp4", b"FAKE-AUDIO-BYTES-HUGE".as_slice()),
        (
            "F_REJECT",
            "audio/mp4",
            b"FAKE-AUDIO-BYTES-REJECT".as_slice(),
        ),
        (
            "F_WITHHELD",
            "audio/mp4",
            b"FAKE-AUDIO-BYTES-WITHHELD".as_slice(),
        ),
    ] {
        c.slack.host_file(id, mime, payload.to_vec());
    }

    // 1. Seed an offline voice message before startup so read-back exercises
    //    the exact same attachment extraction and transcription path.
    let slack_time =
        |at: jiff::Timestamp| format!("{}.{:06}", at.as_second(), at.subsec_nanosecond() / 1000);
    let offline_ts = slack_time(now - jiff::SignedDuration::from_mins(5));
    let offline_url = c.slack.file_url("F_OFFLINE");
    c.slack.say_at(&offline_ts, "D30", "USTEVEN", "", None);
    c.slack.attach_files(
        &offline_ts,
        Some("file_share"),
        json!([{
            "id": "F_OFFLINE",
            "name": "offline_note.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 24,
            "url_private_download": offline_url,
        }]),
    );
    c.slack.read_back_channels(&["D30"]);
    stub.push_ok_transcript("Please check the offline deployment logs.");

    c.run();

    let offline_session = c.session();
    let offline_input = c.input(&offline_session, 0);
    c.finish_turn(&offline_session, 0, "Offline logs checked.");
    wait("offline voice reply posts", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("Offline logs checked."))
    });

    // 2. Live voice-only channel mention (Slack emits `subtype: "slack_audio"`
    //    with `mimetype: "video/mp4"`): verify transcript arrives and the
    //    channel display title is non-empty and transcript-free.
    let before = c.sessions();
    stub.push_ok_transcript("Deploy the hotfix to staging now.");
    let chan_url = c.slack.file_url("F_CHAN");
    let chan_ts = c.slack.mention_with_files(
        "C1",
        "USTEVEN",
        "",
        None,
        json!([{
            "id": "F_CHAN",
            "name": "voice_note.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 21,
            "url_private_download": chan_url,
        }]),
    );
    let chan_session = c.wait_for_new_session(&before);
    let chan_input = c.input(&chan_session, 0);
    c.finish_turn(&chan_session, 0, "Deploying hotfix now.");
    wait("channel voice reply posts", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("Deploying hotfix now."))
    });

    let db = Connection::open(c.env.instrukt_home().join("state/instrukt.db"))?;
    let chan_title: String = db.query_row(
        "SELECT display_title FROM connected_conversations WHERE conversation=?1",
        [format!("C1/{chan_ts}")],
        |row| row.get(0),
    )?;
    assert!(!chan_title.is_empty());

    // 3. Live DM with typed text + two voice clips in order.
    let before = c.sessions();
    stub.push_ok_transcript("First voice note.");
    stub.push_ok_transcript("Second voice note.");
    let clip1_url = c.slack.file_url("F_CLIP1");
    let clip2_url = c.slack.file_url("F_CLIP2");
    c.slack.direct_with_files(
        "D1",
        "USTEVEN",
        "Please prioritize both.",
        None,
        json!([
            {
                "id": "F_CLIP1",
                "name": "clip1.m4a",
                "subtype": "slack_audio",
                "mimetype": "video/mp4",
                "size": 22,
                "url_private_download": clip1_url,
            },
            {
                "id": "F_CLIP2",
                "name": "clip2.ogg",
                "mimetype": "audio/ogg",
                "size": 22,
                "url_private_download": clip2_url,
            }
        ]),
    );
    let dm_session = c.wait_for_new_session(&before);
    let dm_input_0 = c.input(&dm_session, 0);
    c.finish_turn(&dm_session, 0, "Prioritized both notes.");
    wait("dm voice+text reply posts", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("Prioritized both notes."))
    });

    // Verify each validated multipart `file` part carried the exact audio bytes
    // in order (stub already enforces POST /v1/audio/transcriptions, Bearer
    // auth, `model=whisper-1`, and `response_format=json`).
    let requests = stub.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[0].file_bytes, b"FAKE-AUDIO-BYTES-OFFLINE");
    assert_eq!(requests[1].file_bytes, b"FAKE-AUDIO-BYTES-CHAN");
    assert_eq!(requests[2].file_bytes, b"FAKE-AUDIO-BYTES-CLIP1");
    assert_eq!(requests[3].file_bytes, b"FAKE-AUDIO-BYTES-CLIP2");

    // 4. Refused non-member voice message performs zero downloads and zero
    //    transcription calls.
    let downloads_before_stranger = c.slack.file_downloads();
    let transcriptions_before_stranger = stub.count();
    let stranger_url = c.slack.file_url("F_STRANGER");
    c.slack.direct_with_files(
        "D99",
        "USTRANGER",
        "",
        Some("file_share"),
        json!([{
            "id": "F_STRANGER",
            "name": "stranger.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 25,
            "url_private_download": stranger_url,
        }]),
    );
    wait("stranger receives turn-away notice", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.channel == "D99" && post.text.as_deref() == Some(TURN_AWAY))
    });
    assert_eq!(c.slack.file_downloads(), downloads_before_stranger);
    assert_eq!(stub.count(), transcriptions_before_stranger);

    // 5. Transient 503 outage shows unavailable status and notice, defers turn
    //    start, and succeeds on JetStream redelivery after advancing the
    //    controlled clock.
    let before = c.sessions();
    stub.push_json(503, r#"{"error":"RAW-STT-503-BODY-SECRET"}"#);
    stub.push_ok_transcript("Retry succeeded after outage.");
    let retry_url = c.slack.file_url("F_RETRY");
    let retry_ts = c.slack.direct_with_files(
        "D5",
        "USTEVEN",
        "",
        Some("file_share"),
        json!([{
            "id": "F_RETRY",
            "name": "retry.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 22,
            "url_private_download": retry_url,
        }]),
    );
    wait("transient 503 shows unavailable status", || {
        c.slack.status("D5", &retry_ts).as_deref() == Some(UNAVAILABLE)
    });
    assert_eq!(c.sessions().len(), before.len());

    // The notice is owed after one minute and the retry runs after two. The
    // notice's post is waited for in between, so the outage still stands when
    // it is due and every later message is numbered after it.
    clock.advance(1);
    let notice = format!("<@USTEVEN> {NOTICE}");
    wait("the member sees the unavailable notice", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.text.as_deref() == Some(notice.as_str()))
    });
    clock.advance(2);
    let retry_session = c.wait_for_new_session(&before);
    let retry_full = c.input(&retry_session, 0);
    let retry_member_start = retry_full
        .find("[Member (")
        .ok_or("retry input missing member frame")?;
    let retry_member_input = &retry_full[retry_member_start..];
    c.finish_turn(&retry_session, 0, "Recovered.");
    wait("retry reply posts", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("Recovered."))
    });

    // 6. Untranscribable voice messages still start a turn with explicit notice:
    //    6a) Oversized (> 25 MB advertised) makes zero Slack downloads.
    let downloads_before_huge = c.slack.file_downloads();
    let transcriptions_before_huge = stub.count();
    let huge_url = c.slack.file_url("F_HUGE");
    c.slack.direct_with_files(
        "D1",
        "USTEVEN",
        "",
        Some("file_share"),
        json!([{
            "id": "F_HUGE",
            "name": "huge.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 26_000_000,
            "url_private_download": huge_url,
        }]),
    );
    wait(
        "oversized voice message delivers as untranscribable",
        || c.runtime.message_count(&dm_session) == 2,
    );
    let huge_input = c.input(&dm_session, 1);
    assert_eq!(c.slack.file_downloads(), downloads_before_huge);
    assert_eq!(stub.count(), transcriptions_before_huge);
    c.finish_turn(&dm_session, 1, "That clip was too large.");
    wait("oversized reply posts", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("That clip was too large."))
    });

    //    6b) Endpoint 422 rejection delivers as untranscribable without leaking
    //        raw server body.
    stub.push_json(422, r#"{"error":"RAW-STT-422-BODY-SECRET"}"#);
    let reject_url = c.slack.file_url("F_REJECT");
    c.slack.direct_with_files(
        "D1",
        "USTEVEN",
        "",
        Some("file_share"),
        json!([{
            "id": "F_REJECT",
            "name": "corrupt.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 23,
            "url_private_download": reject_url,
        }]),
    );
    wait(
        "422-rejected voice message delivers as untranscribable",
        || c.runtime.message_count(&dm_session) == 3,
    );
    let reject_input = c.input(&dm_session, 2);
    assert!(!reject_input.contains("RAW-STT-422-BODY-SECRET"));
    c.finish_turn(&dm_session, 2, "Audio could not be decoded.");
    wait("422 reply posts", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("Audio could not be decoded."))
    });

    //    6c) Invalid `llm.transcription` withholds only transcription while the
    //        runner and conversations keep serving; voice clips arrive as
    //        untranscribable with zero downloads or transcription calls.
    c.stop_runner();
    let global_cfg = c.env.instrukt_home().join("instrukt.yaml");
    let current_yaml = std::fs::read_to_string(&global_cfg)?;
    let broken_yaml = current_yaml.replace("${STT_API_KEY}", "${MISSING_STT_KEY}");
    assert_ne!(current_yaml, broken_yaml);
    std::fs::write(&global_cfg, broken_yaml)?;
    c.run();

    wait(
        "Slack connector publishes connected state after invalid llm.transcription",
        || {
            c.conversations().connectors.iter().any(|entry| {
                entry.company == "acme"
                    && entry.connector == "slack"
                    && entry.state == ConnectionState::Connected
                    && entry.failure.is_none()
            })
        },
    );

    let downloads_before_withheld = c.slack.file_downloads();
    let transcriptions_before_withheld = stub.count();
    let withheld_url = c.slack.file_url("F_WITHHELD");
    c.slack.direct_with_files(
        "D1",
        "USTEVEN",
        "",
        Some("file_share"),
        json!([{
            "id": "F_WITHHELD",
            "name": "withheld.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 25,
            "url_private_download": withheld_url,
        }]),
    );
    wait(
        "withheld llm.transcription delivers voice as untranscribable",
        || c.runtime.message_count(&dm_session) == 4,
    );
    let withheld_input = c.input(&dm_session, 3);
    assert_eq!(c.slack.file_downloads(), downloads_before_withheld);
    assert_eq!(stub.count(), transcriptions_before_withheld);
    c.finish_turn(&dm_session, 3, "Transcription is not configured right now.");
    wait("withheld reply posts", || {
        c.slack.posts().iter().any(|post| {
            post.markdown.as_deref() == Some("Transcription is not configured right now.")
        })
    });

    insta::assert_snapshot!(
        "voice-messages-delivered",
        [
            offline_input.as_str(),
            chan_input.as_str(),
            dm_input_0.as_str(),
            retry_member_input,
            huge_input.as_str(),
            reject_input.as_str(),
            withheld_input.as_str(),
        ]
        .join("\n---\n")
    );

    // 7. Confidentiality & storage audit: transcripts, raw audio bytes, raw
    //    upstream error bodies, and API keys never appear in state DB metadata,
    //    `instrukt events status`, logs, or files under `INSTRUKT_HOME`.
    let forbidden_labels = [
        "offline transcript",
        "channel transcript",
        "dm clip 1 transcript",
        "dm clip 2 transcript",
        "retried transcript",
        "configured transcription credential",
        "raw 503 response body",
        "raw 422 response body",
        "raw audio payload prefix",
    ];
    let forbidden_values = [
        "Please check the offline deployment logs.",
        "Deploy the hotfix to staging now.",
        "First voice note.",
        "Second voice note.",
        "Retry succeeded after outage.",
        api_key,
        "RAW-STT-503-BODY-SECRET",
        "RAW-STT-422-BODY-SECRET",
        "FAKE-AUDIO-BYTES",
    ];

    let status_json = c.status().to_string();
    for (idx, marker) in forbidden_values.iter().enumerate() {
        let label = forbidden_labels[idx];
        assert!(
            !status_json.contains(marker),
            "events status leaked forbidden {label}"
        );
    }

    // Stop the runner before auditing on-disk state and logs so buffered writes
    // flush and no live runner creates or unlinks transient files during scans.
    c.stop_runner();

    {
        let mut stmt = db.prepare(
            "SELECT COALESCE(display_title, ''), COALESCE(failure, '') FROM connected_conversations",
        )?;
        let conv_rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in conv_rows {
            let (title, failure) = row?;
            for (idx, marker) in forbidden_values.iter().enumerate() {
                let label = forbidden_labels[idx];
                assert!(
                    !title.contains(marker),
                    "display_title leaked forbidden {label}"
                );
                assert!(
                    !failure.contains(marker),
                    "binding failure leaked forbidden {label}"
                );
            }
        }

        let mut turn_stmt = db.prepare("SELECT COALESCE(failure, '') FROM conversation_turns")?;
        let turn_rows = turn_stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in turn_rows {
            let failure = row?;
            for (idx, marker) in forbidden_values.iter().enumerate() {
                let label = forbidden_labels[idx];
                assert!(
                    !failure.contains(marker),
                    "turn failure leaked forbidden {label}"
                );
            }
        }
    }
    drop(db);

    let mut log_files = Vec::new();
    collect_files(&c.env.log_dir(), &mut log_files);
    for path in log_files {
        let bytes = std::fs::read(&path)?;
        let text = String::from_utf8_lossy(&bytes);
        for (idx, marker) in forbidden_values.iter().enumerate() {
            let label = forbidden_labels[idx];
            assert!(
                !text.contains(marker),
                "log file {} leaked forbidden {label}",
                path.display()
            );
        }
    }

    let mut home_files = Vec::new();
    collect_files(&c.env.instrukt_home(), &mut home_files);
    for path in home_files {
        let bytes = std::fs::read(&path)?;
        assert!(
            !bytes
                .windows(b"FAKE-AUDIO-BYTES".len())
                .any(|w| w == b"FAKE-AUDIO-BYTES"),
            "audio bytes persisted on disk at {}",
            path.display()
        );
    }
    Ok(())
}

// spec: project/instrukt/spec/feature/company/message-attachments UC-MA2
#[test]
fn non_audio_attachments_are_delivered_readable_and_undeliverable_files_are_marked()
-> Result<(), Box<dyn std::error::Error>> {
    let mut c = Company::new("");
    let pdf_bytes = b"%PDF-1.7-INVOICE-PAYLOAD";
    let md_bytes = b"# Company Notes\nRevenue grew 20%.\n";

    c.slack
        .host_file("F_PDF", "application/pdf", pdf_bytes.to_vec());
    c.slack
        .host_file("F_MD", "text/markdown", md_bytes.to_vec());
    c.run();

    let pdf_url = c.slack.file_url("F_PDF");
    let md_url = c.slack.file_url("F_MD");
    let unpermitted_url = c.slack.file_url("F_UNPERMITTED");

    // Turn 0: non-audio file alone (no typed text).
    c.slack.direct_with_files(
        "D2",
        "USTEVEN",
        "",
        Some("file_share"),
        json!([{
            "id": "F_PDF",
            "name": "invoice.pdf",
            "mimetype": "application/pdf",
            "size": pdf_bytes.len(),
            "url_private_download": pdf_url,
        }]),
    );
    let session = c.session();
    let turn0_files = c.runtime.message_attachments(&session, 0);
    assert_eq!(turn0_files.len(), 1);
    assert_eq!(turn0_files[0].name, "invoice.pdf");
    assert_eq!(turn0_files[0].mime_type, "application/pdf");
    assert_eq!(std::fs::read(&turn0_files[0].path)?, pdf_bytes);
    c.finish_turn(&session, 0, "Got the PDF.");
    wait("first non-audio reply posts", || c.slack.posts().len() == 1);

    // Turn 1: non-audio file with typed text.
    c.slack.direct_with_files(
        "D2",
        "USTEVEN",
        "Please review these notes.",
        None,
        json!([{
            "id": "F_MD",
            "name": "notes.md",
            "mimetype": "text/markdown",
            "size": md_bytes.len(),
            "url_private_download": md_url,
        }]),
    );
    wait("second non-audio turn arrives", || {
        c.runtime.message_count(&session) == 2
    });
    let turn1_files = c.runtime.message_attachments(&session, 1);
    assert_eq!(turn1_files.len(), 1);
    assert_eq!(turn1_files[0].name, "notes.md");
    assert_eq!(turn1_files[0].mime_type, "text/markdown");
    assert_eq!(std::fs::read(&turn1_files[0].path)?, md_bytes);
    c.finish_turn(&session, 1, "Reviewed the notes.");
    wait("second non-audio reply posts", || {
        c.slack.posts().len() == 2
    });

    // Turn 2: undeliverable file arrives named and marked as not delivered.
    c.slack.direct_with_files(
        "D2",
        "USTEVEN",
        "Please review this file.",
        None,
        json!([{
            "id": "F_UNPERMITTED",
            "name": "private.pdf",
            "mimetype": "application/pdf",
            "size": 40,
            "url_private_download": unpermitted_url,
        }]),
    );
    wait("third non-audio turn arrives", || {
        c.runtime.message_count(&session) == 3
    });
    assert!(c.runtime.message_attachments(&session, 2).is_empty());
    c.finish_turn(
        &session,
        2,
        "Noted that private.pdf could not be delivered.",
    );
    wait("third non-audio reply posts", || c.slack.posts().len() == 3);

    insta::assert_snapshot!(
        "non-audio-attachments-delivered",
        format!(
            "{}\n---\n{}\n---\n{}",
            c.input(&session, 0),
            c.input(&session, 1),
            c.input(&session, 2)
        )
    );

    // Stop the runner before scanning INSTRUKT_HOME so transient runner files
    // cannot disappear between directory enumeration and reading.
    c.stop_runner();

    // Zero copy of file bytes anywhere inside INSTRUKT_HOME.
    let mut home_files = Vec::new();
    collect_files(&c.env.instrukt_home(), &mut home_files);
    for path in home_files {
        let bytes = std::fs::read(&path)?;
        for marker in [pdf_bytes.as_slice(), md_bytes.as_slice()] {
            assert!(
                !bytes.windows(marker.len()).any(|w| w == marker),
                "file bytes persisted under INSTRUKT_HOME at {}",
                path.display()
            );
        }
    }

    Ok(())
}

// spec: project/instrukt/spec/feature/company/message-attachments UC-MA3
#[test]
fn voice_transcript_echo_posts_before_turn_excludes_context_and_handles_edge_cases()
-> Result<(), Box<dyn std::error::Error>> {
    let mut c = Company::new("");
    let now: jiff::Timestamp = "2026-11-20T12:00:00Z".parse()?;
    let mut clock = OperatorClock::on(&mut c.env, &now.to_string());

    let stub = TranscriptionStub::start();
    patch_global(
        &c.env,
        &format!(
            "llm: {{transcription: {{url: '{}', model: 'whisper-1', timeout: 15}}}}",
            stub.base_url()
        ),
    );

    // Add a workspace member whose display name contains characters that would
    // break mrkdwn if not rendered via Slack rich_text blocks.
    c.slack.add_person(Person::member(
        "UEXACT",
        "Ann*a_B",
        "Anna Example",
        "anna.exact@example.com",
    ));

    for (id, payload) in [
        ("F_DM", b"AUDIO-DM".as_slice()),
        ("F_CH1", b"AUDIO-CH1".as_slice()),
        ("F_CH2", b"AUDIO-CH2".as_slice()),
        ("F_UNNAMED", b"AUDIO-UNNAMED".as_slice()),
        ("F_FAIL_POST", b"AUDIO-FAIL-POST".as_slice()),
        ("F_REDELIVER", b"AUDIO-REDELIVER".as_slice()),
        ("F_BAD_STT", b"AUDIO-BAD-STT".as_slice()),
    ] {
        c.slack.host_file(id, "audio/mp4", payload.to_vec());
    }

    c.run();

    // 1. DM voice message + typed text from speaker with special characters:
    //    platform posts ONLY the verbatim transcript BEFORE the agent's answer
    //    arrives, then the agent's answer lands as a second post.
    let before = c.sessions();
    stub.push_ok_transcript("Check *the* _invoice_ <!here> & confirm.");
    let dm_url = c.slack.file_url("F_DM");
    c.slack.direct_with_files(
        "D10",
        "UEXACT",
        "Typed note alongside voice.",
        None,
        json!([{
            "id": "F_DM",
            "name": "dm_clip.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 8,
            "url_private_download": dm_url,
        }]),
    );
    let dm_session = c.wait_for_new_session(&before);
    // Echo is ALREADY posted before finish_turn is even called!
    let posts_before_reply = c.slack.raw_posts();
    assert_eq!(posts_before_reply.len(), 1);
    let dm_echo = &posts_before_reply[0];
    assert_eq!(dm_echo["channel"], "D10");
    assert!(dm_echo.get("thread_ts").is_none());
    assert_eq!(dm_echo["mrkdwn"], false);
    assert_eq!(dm_echo["parse"], "none");
    assert_eq!(dm_echo["link_names"], false);
    assert_eq!(
        dm_echo["metadata"]["event_type"],
        "instrukt_voice_transcript"
    );
    let dm_elements = dm_echo["blocks"][0]["elements"]
        .as_array()
        .ok_or("missing dm echo rich_text elements")?;
    assert_eq!(dm_elements[0]["elements"][0]["text"], "Ann*a_B");
    assert_eq!(dm_elements[0]["elements"][0]["style"]["bold"], true);
    assert_eq!(dm_elements[0]["elements"][1]["text"], " said:");
    assert!(dm_elements[0]["elements"][1].get("style").is_none());
    assert_eq!(
        dm_elements[1]["elements"][0]["text"],
        "Check *the* _invoice_ <!here> & confirm."
    );
    // Typed text is NOT in the echo.
    assert!(
        !dm_echo.to_string().contains("Typed note alongside voice."),
        "typed text must not appear in voice transcript echo"
    );

    c.finish_turn(&dm_session, 0, "Invoice confirmed.");
    wait("DM answer lands as second post", || {
        c.slack
            .posts()
            .iter()
            .any(|p| p.channel == "D10" && p.markdown.as_deref() == Some("Invoice confirmed."))
    });
    assert_eq!(c.slack.raw_posts().len(), 2);

    // 2. Shared channel mention with two voice clips -> posted in voice
    //    message's thread with both quotes in message order, then excluded from
    //    a later follow-up's conversation context when the earlier turn did not
    //    leave a session-origin boundary (simulated by a fresh thread follow-up
    //    after an error or direct history check).
    let before = c.sessions();
    stub.push_ok_transcript("First channel clip.");
    stub.push_ok_transcript("Second channel clip.");
    let ch1_url = c.slack.file_url("F_CH1");
    let ch2_url = c.slack.file_url("F_CH2");
    let chan_ts = c.slack.mention_with_files(
        "C1",
        "UEXACT",
        "",
        None,
        json!([
            {
                "id": "F_CH1",
                "name": "ch1.m4a",
                "subtype": "slack_audio",
                "mimetype": "video/mp4",
                "size": 9,
                "url_private_download": ch1_url,
            },
            {
                "id": "F_CH2",
                "name": "ch2.m4a",
                "subtype": "slack_audio",
                "mimetype": "video/mp4",
                "size": 9,
                "url_private_download": ch2_url,
            }
        ]),
    );
    let chan_session = c.wait_for_new_session(&before);
    let raw_after_chan = c.slack.raw_posts();
    let chan_echo = raw_after_chan.last().ok_or("missing channel echo")?;
    assert_eq!(chan_echo["channel"], "C1");
    assert_eq!(chan_echo["thread_ts"], chan_ts);
    let chan_elements = chan_echo["blocks"][0]["elements"]
        .as_array()
        .ok_or("missing channel echo elements")?;
    assert_eq!(chan_elements.len(), 3);
    assert_eq!(
        chan_elements[1]["elements"][0]["text"],
        "First channel clip."
    );
    assert_eq!(
        chan_elements[2]["elements"][0]["text"],
        "Second channel clip."
    );

    // Fail the first turn without replying (idle without reply settles it with
    // standard error reply which has no PostOrigin) so a follow-up in the same
    // thread scans past the echo post — proving read_context excludes the echo!
    c.finish_idle_without_reply(&chan_session, None);
    wait("standard error reply posts after idle turn", || {
        c.slack.posts().iter().any(|p| {
            p.channel == "C1"
                && p.thread.as_deref() == Some(chan_ts.as_str())
                && p.markdown.is_some()
        })
    });
    c.slack
        .mention("C1", "UEXACT", "Follow up question.", Some(&chan_ts));
    wait("follow-up arrives in channel session", || {
        c.runtime.message_count(&chan_session) == 2
    });
    let followup_input = c.input(&chan_session, 1);
    assert!(
        !followup_input.contains("First channel clip.")
            && !followup_input.contains("Second channel clip."),
        "platform transcript echo must be excluded from later conversation context:\n{followup_input}"
    );
    c.finish_turn(&chan_session, 1, "Follow-up answered.");
    wait("follow-up answer posts", || {
        c.slack
            .posts()
            .iter()
            .any(|p| p.markdown.as_deref() == Some("Follow-up answered."))
    });

    // 3. Unnamed speaker (UBRAM has empty display_name and real_name) ->
    //    quote-only post without a name header.
    let before = c.sessions();
    stub.push_ok_transcript("Unnamed speaker clip.");
    let unnamed_url = c.slack.file_url("F_UNNAMED");
    c.slack.direct_with_files(
        "D11",
        "UBRAM",
        "",
        None,
        json!([{
            "id": "F_UNNAMED",
            "name": "unnamed.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 13,
            "url_private_download": unnamed_url,
        }]),
    );
    let unnamed_session = c.wait_for_new_session(&before);
    let unnamed_echo = c
        .slack
        .raw_posts()
        .into_iter()
        .find(|p| p["channel"] == "D11")
        .ok_or("missing unnamed echo")?;
    let unnamed_elements = unnamed_echo["blocks"][0]["elements"]
        .as_array()
        .ok_or("missing unnamed echo elements")?;
    assert_eq!(unnamed_elements.len(), 1);
    assert_eq!(unnamed_elements[0]["type"], "rich_text_quote");
    assert_eq!(
        unnamed_elements[0]["elements"][0]["text"],
        "Unnamed speaker clip."
    );
    c.finish_turn(&unnamed_session, 0, "Got it.");
    wait("unnamed answer posts", || {
        c.slack
            .posts()
            .iter()
            .any(|p| p.channel == "D11" && p.markdown.as_deref() == Some("Got it."))
    });

    // 4. Failed transcript post does not hold the turn; agent still runs and replies.
    let before = c.sessions();
    stub.push_ok_transcript("Echo post will fail.");
    c.slack.fail_next_post("channel_not_found");
    let fail_url = c.slack.file_url("F_FAIL_POST");
    c.slack.direct_with_files(
        "D12",
        "UEXACT",
        "",
        None,
        json!([{
            "id": "F_FAIL_POST",
            "name": "fail_post.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 15,
            "url_private_download": fail_url,
        }]),
    );
    let fail_session = c.wait_for_new_session(&before);
    assert!(c.input(&fail_session, 0).contains("Echo post will fail."));
    c.finish_turn(&fail_session, 0, "Answered despite echo error.");
    wait("answer posts even when echo failed", || {
        c.slack.posts().iter().any(|p| {
            p.channel == "D12" && p.markdown.as_deref() == Some("Answered despite echo error.")
        })
    });
    assert!(
        !c.slack
            .raw_posts()
            .iter()
            .any(|p| p["channel"] == "D12"
                && p["metadata"]["event_type"] == "instrukt_voice_transcript"),
        "failed echo should not have landed in Slack"
    );

    // 5. Redelivery after a failed turn (plus runner restart) does NOT post the
    //    transcript a second time.
    let before = c.sessions();
    stub.push_ok_transcript("Only echo on first attempt.");
    stub.push_ok_transcript("Only echo on first attempt.");
    let redeliver_url = c.slack.file_url("F_REDELIVER");
    c.slack.direct_with_files(
        "D13",
        "UEXACT",
        "",
        None,
        json!([{
            "id": "F_REDELIVER",
            "name": "redeliver.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 15,
            "url_private_download": redeliver_url,
        }]),
    );
    let redeliver_session = c.wait_for_new_session(&before);
    c.fail_turn(&redeliver_session);
    // Wait until retry_pending is recorded, then restart runner to prove
    // restart-surviving deduplication on redelivery.
    let db = Connection::open(c.env.instrukt_home().join("state/instrukt.db"))?;
    wait("failed voice turn enters retry_pending", || {
        db.query_row(
            "SELECT attempt_status FROM conversation_turns WHERE conversation='D13'",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .as_deref()
            == Some("retry_pending")
    });
    c.stop_runner();
    clock.advance(3);
    c.run();
    wait("redelivered voice turn starts second attempt", || {
        c.runtime.message_count(&redeliver_session) == 2
    });
    c.finish_turn(&redeliver_session, 1, "Recovered after restart.");
    wait("recovered answer posts", || {
        c.slack.posts().iter().any(|p| {
            p.channel == "D13" && p.markdown.as_deref() == Some("Recovered after restart.")
        })
    });
    let d13_echo_count = c
        .slack
        .raw_posts()
        .iter()
        .filter(|p| {
            p["channel"] == "D13" && p["metadata"]["event_type"] == "instrukt_voice_transcript"
        })
        .count();
    assert_eq!(
        d13_echo_count, 1,
        "redelivered voice message must echo once"
    );

    // 6. Untranscribable voice message posts no transcript echo and notifies agent.
    let before = c.sessions();
    stub.push_json(422, r#"{"error":"bad codec"}"#);
    let bad_url = c.slack.file_url("F_BAD_STT");
    c.slack.direct_with_files(
        "D14",
        "UEXACT",
        "",
        None,
        json!([{
            "id": "F_BAD_STT",
            "name": "bad.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 13,
            "url_private_download": bad_url,
        }]),
    );
    let bad_session = c.wait_for_new_session(&before);
    assert!(
        c.input(&bad_session, 0)
            .contains("could not be transcribed")
    );
    c.finish_turn(&bad_session, 0, "Please type your message.");
    wait("untranscribable answer posts", || {
        c.slack.posts().iter().any(|p| {
            p.channel == "D14" && p.markdown.as_deref() == Some("Please type your message.")
        })
    });
    assert!(
        !c.slack
            .raw_posts()
            .iter()
            .any(|p| p["channel"] == "D14"
                && p["metadata"]["event_type"] == "instrukt_voice_transcript"),
        "untranscribable voice clip must not post an echo"
    );

    Ok(())
}
