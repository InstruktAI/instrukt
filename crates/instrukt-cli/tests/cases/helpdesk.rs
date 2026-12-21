//! Real-binary CLI integration tests for `instrukt helpdesk export` and
//! `instrukt helpdesk erase` (`project/instrukt/spec/feature/runner/procedure-isolation`,
//! `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).

use crate::common::TestEnv;
use instrukt_core::home::Home;
use instrukt_core::state_db::{StoreDb, rusqlite::params};
use instrukt_runner::jailed::helpdesk_store;

#[test]
fn cli_helpdesk_export_and_erase_wipe_bytes_without_touching_state_db_or_activity_db() {
    let env = TestEnv::new();
    let home = Home::at_user_home(env.home().to_path_buf());

    // Seed state/helpdesk.db directly with two customers' conversations, turns, and steps.
    {
        let mut db = StoreDb::open(&helpdesk_store(&home)).unwrap();
        db.enable_secure_delete().unwrap();
        db.write(|tx| -> Result<(), instrukt_core::state_db::StoreError> {
            tx.execute(
                "INSERT INTO helpdesk_conversations
                     (id, company, procedure_id, principal_kind, principal_id, verified_email, status, created_at, updated_at)
                 VALUES ('conv_alice', 'acme', 'company/procedure/help', 'customer', 'cust-alice', 'Alice@Example.com', 'active', '2026-12-20T10:00:00Z', '2026-12-20T10:01:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_turns
                     (id, conversation_id, ordinal, request_id, verified_email, input_text, reply_text, provider, model, status, created_at, completed_at)
                 VALUES ('turn_alice_pre', 'conv_alice', 1, 'r1', NULL, 'PRE_VERIFY_ALICE_TEXT', 'Please verify', 'openrouter', 'm', 'completed', '2026-12-20T10:00:00Z', '2026-12-20T10:00:05Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_turns
                     (id, conversation_id, ordinal, request_id, verified_email, input_text, reply_text, provider, model, status, created_at, completed_at)
                 VALUES ('turn_alice_2', 'conv_alice', 2, 'r2', 'Alice@Example.com', 'ALICE_ORDER_98765', 'Order 98765 shipped', 'openrouter', 'm', 'completed', '2026-12-20T10:00:30Z', '2026-12-20T10:01:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_steps
                     (conversation_id, turn_id, attempt, ordinal, company, procedure_id, verified_email, provider, model, tool_kind, tool_target, arguments_json, decision, outcome, result_text, created_at, completed_at)
                 VALUES ('conv_alice', 'turn_alice_2', 1, 1, 'acme', 'company/procedure/help', 'Alice@Example.com', 'openrouter', 'm', 'mcp', 'erp/orders', '{\"order\":\"98765\"}', 'allowed', 'succeeded', 'ALICE_STREET_42', '2026-12-20T10:00:35Z', '2026-12-20T10:00:36Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_conversations
                     (id, company, procedure_id, principal_kind, principal_id, verified_email, status, created_at, updated_at)
                 VALUES ('conv_bob', 'acme', 'company/procedure/help', 'customer', 'cust-bob', 'bob@example.com', 'active', '2026-12-20T10:00:00Z', '2026-12-20T10:01:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_turns
                     (id, conversation_id, ordinal, request_id, verified_email, input_text, reply_text, provider, model, status, created_at, completed_at)
                 VALUES ('turn_bob', 'conv_bob', 1, 'b1', 'bob@example.com', 'BOB_STAY_INTACT', 'Hi Bob', 'openrouter', 'm', 'completed', '2026-12-20T10:00:00Z', '2026-12-20T10:00:05Z')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    assert!(!home.state_db_file().exists());

    // 1. Export via real CLI binary (case-insensitive email match).
    let export_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "export",
                "--company",
                "acme",
                "--email",
                "alice@example.com",
                "--json",
            ],
        )
        .success();
    let export_json: serde_json::Value =
        serde_json::from_slice(&export_out.get_output().stdout).unwrap();
    assert_eq!(export_json["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(export_json["turns"].as_array().unwrap().len(), 2);
    assert_eq!(export_json["steps"].as_array().unwrap().len(), 1);

    // 2. Malformed email is refused fail-closed.
    env.run(
        env.home(),
        [
            "helpdesk",
            "erase",
            "--company",
            "acme",
            "--email",
            "not-an-email",
        ],
    )
    .failure();

    // 3. Erase via real CLI binary.
    let erase_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "erase",
                "--company",
                "acme",
                "--email",
                "  ALICE@EXAMPLE.COM  ",
                "--json",
            ],
        )
        .success();
    let erase_json: serde_json::Value =
        serde_json::from_slice(&erase_out.get_output().stdout).unwrap();
    assert_eq!(erase_json["conversations_deleted"], 1);
    assert_eq!(erase_json["turns_deleted"], 2);
    assert_eq!(erase_json["steps_deleted"], 1);
    assert_eq!(erase_json["vacuumed"], true);

    // 4. state/instrukt.db was never created/touched, and activity.db holds no visitor email.
    assert!(!home.state_db_file().exists());
    if home.activity_db_file().exists() {
        let act_bytes = std::fs::read(home.activity_db_file()).unwrap();
        assert!(
            !act_bytes
                .windows(b"alice@example.com".len())
                .any(|w| w.eq_ignore_ascii_case(b"alice@example.com")),
            "GDPR erase must not leak visitor email into state/activity.db"
        );
    }

    // 5. Zero residual erased bytes in state/helpdesk.db or helpdesk.db-wal.
    let db_bytes = std::fs::read(home.helpdesk_db_file()).unwrap();
    for secret in [
        b"PRE_VERIFY_ALICE_TEXT".as_slice(),
        b"ALICE_ORDER_98765".as_slice(),
        b"ALICE_STREET_42".as_slice(),
        b"Alice@Example.com".as_slice(),
    ] {
        assert!(
            !db_bytes.windows(secret.len()).any(|w| w == secret),
            "erased marker {:?} lingered in state/helpdesk.db",
            String::from_utf8_lossy(secret)
        );
    }
    let wal_path = home.state_dir().join("helpdesk.db-wal");
    if wal_path.exists() {
        let wal_bytes = std::fs::read(&wal_path).unwrap();
        assert!(
            !wal_bytes
                .windows(b"ALICE_ORDER_98765".len())
                .any(|w| w == b"ALICE_ORDER_98765"),
            "erased data lingered in helpdesk.db-wal"
        );
    }

    // 6. Bob's record remains intact.
    let bob_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "export",
                "--company",
                "acme",
                "--email",
                "bob@example.com",
                "--json",
            ],
        )
        .success();
    let bob_json: serde_json::Value = serde_json::from_slice(&bob_out.get_output().stdout).unwrap();
    assert_eq!(bob_json["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(bob_json["turns"][0]["input_text"], "BOB_STAY_INTACT");

    // 7. Re-running export for Alice now returns empty lists.
    let _ = params![];
    let after_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "export",
                "--company",
                "acme",
                "--email",
                "alice@example.com",
                "--json",
            ],
        )
        .success();
    let after_json: serde_json::Value =
        serde_json::from_slice(&after_out.get_output().stdout).unwrap();
    assert!(after_json["conversations"].as_array().unwrap().is_empty());
    assert!(after_json["turns"].as_array().unwrap().is_empty());
    assert!(after_json["steps"].as_array().unwrap().is_empty());
}

#[test]
fn cli_helpdesk_list_resume_and_erase_by_channel() {
    let env = TestEnv::new();
    let home = Home::at_user_home(env.home().to_path_buf());
    let company_dir = home.company_dir(&instrukt_core::ids::ProjectSlug::parse("acme").unwrap());
    std::fs::create_dir_all(&company_dir).unwrap();
    std::fs::write(
        company_dir.join(instrukt_core::config::COMPANY_DOCUMENT),
        format!(
            "schema_version: {}\ncompany: acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();

    {
        let mut db = StoreDb::open(&helpdesk_store(&home)).unwrap();
        db.enable_secure_delete().unwrap();
        db.write(|tx| -> Result<(), instrukt_core::state_db::StoreError> {
            tx.execute(
                "INSERT INTO helpdesk_channels
                     (channel_ref, company, connector, conversation, sender_id, state, verified_email, verified_at, created_at, updated_at)
                 VALUES ('hdch_verified01', 'acme', 'chat_a', 'conv-1', 'u1', 'handed_over', 'alex@example.test', '2026-12-21T09:00:00Z', '2026-12-21T09:00:00Z', '2026-12-21T09:05:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_channels
                     (channel_ref, company, connector, conversation, sender_id, state, created_at, updated_at)
                 VALUES ('hdch_unver02', 'acme', 'chat_a', 'conv-2', 'u2', 'awaiting_human', '2026-12-21T09:00:00Z', '2026-12-21T09:02:00Z')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    let list_out = env
        .run(
            env.home(),
            ["helpdesk", "list", "--company", "acme", "--json"],
        )
        .success();
    let listed: serde_json::Value = serde_json::from_slice(&list_out.get_output().stdout).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 2);

    // Resuming an unverified channel fails closed.
    env.run(
        env.home(),
        [
            "helpdesk",
            "resume",
            "--company",
            "acme",
            "--channel",
            "hdch_unver02",
        ],
    )
    .failure();

    // Resuming a handed-over verified channel transitions it back to verified.
    let resume_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "resume",
                "--company",
                "acme",
                "--channel",
                "hdch_verified01",
                "--json",
            ],
        )
        .success();
    let resumed: serde_json::Value =
        serde_json::from_slice(&resume_out.get_output().stdout).unwrap();
    assert_eq!(resumed["state"], "verified");

    // Erasing a never-verified human-only visitor channel by opaque --channel ref works cleanly.
    let erase_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "erase",
                "--company",
                "acme",
                "--channel",
                "hdch_unver02",
                "--json",
            ],
        )
        .success();
    let erased: serde_json::Value = serde_json::from_slice(&erase_out.get_output().stdout).unwrap();
    assert_eq!(erased["channels_deleted"], 1);
    assert_eq!(erased["vacuumed"], true);
    assert!(!home.activity_db_file().exists());
}

#[test]
fn cli_helpdesk_website_chat_export_and_erase_by_email_and_channel() {
    let env = TestEnv::new();
    let home = Home::at_user_home(env.home().to_path_buf());

    // Seed schema v3 state/helpdesk.db with:
    // - acme verified website visitor (`web_alice`, pre-verification message + notice + reply + markers)
    // - acme unverified website visitor (`web_carol`, pre-verification message + reply + marker)
    // - acme unrelated website visitor (`web_bob`, must stay intact)
    // - other-co control visitor with the SAME email as Alice (`web_other`, must stay intact)
    // - acme shared multi-sender room (`room_shared` with two senders `u_erase` and `u_keep`)
    {
        let mut db = StoreDb::open(&helpdesk_store(&home)).unwrap();
        db.enable_secure_delete().unwrap();
        db.write(|tx| -> Result<(), instrukt_core::state_db::StoreError> {
            // Alice on acme (verified website visitor)
            tx.execute(
                "INSERT INTO website_chat_conversations
                     (id, company, connector, token_hash, origin, created_at, last_seen_at)
                 VALUES ('web_alice', 'acme', 'website', X'1111111111111111111111111111111111111111111111111111111111111111', 'https://acme.example.test', '2026-12-21T08:00:00Z', '2026-12-21T08:05:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO website_chat_messages (conversation, author, client_id, body, created_at)
                 VALUES
                   ('web_alice', 'visitor', 'c1', 'PRE_VERIFY_WEB_ALICE_MSG', '2026-12-21T08:00:00Z'),
                   ('web_alice', 'notice', 'v1', 'EMAIL_WALL_NOTICE_ALICE', '2026-12-21T08:02:00Z'),
                   ('web_alice', 'agent', NULL, 'POST_VERIFY_WEB_ALICE_REPLY', '2026-12-21T08:05:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_channels
                     (channel_ref, company, connector, conversation, sender_id, state, verified_email, verified_at, created_at, updated_at)
                 VALUES ('hdch_web_alice', 'acme', 'website', 'web_alice', 'visitor:web_alice', 'verified', 'Alice@Example.test', '2026-12-21T08:02:00Z', '2026-12-21T08:00:00Z', '2026-12-21T08:05:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_processed_messages (company, connector, conversation, message_id, created_at)
                 VALUES
                   ('acme', 'website', 'web_alice', 'm:1', '2026-12-21T08:00:00Z'),
                   ('acme', 'website', 'web_alice', 'm:2', '2026-12-21T08:01:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_daily_usage (company, verified_email, utc_day, turn_count, updated_at)
                 VALUES ('acme', 'alice@example.test', '2026-12-21', 2, '2026-12-21T08:05:00Z')",
                [],
            )
            .unwrap();

            // Carol on acme (unverified website visitor erased via --channel)
            tx.execute(
                "INSERT INTO website_chat_conversations
                     (id, company, connector, token_hash, origin, created_at, last_seen_at)
                 VALUES ('web_carol', 'acme', 'website', X'2222222222222222222222222222222222222222222222222222222222222222', 'https://acme.example.test', '2026-12-21T08:10:00Z', '2026-12-21T08:11:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO website_chat_messages (conversation, author, client_id, body, created_at)
                 VALUES
                   ('web_carol', 'visitor', 'c1', 'PRE_VERIFY_WEB_CAROL_MSG', '2026-12-21T08:10:00Z'),
                   ('web_carol', 'agent', NULL, 'OWNER_NOTIFIED_CAROL_REPLY', '2026-12-21T08:11:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_channels
                     (channel_ref, company, connector, conversation, sender_id, state, created_at, updated_at)
                 VALUES ('hdch_web_carol', 'acme', 'website', 'web_carol', 'visitor:web_carol', 'awaiting_human', '2026-12-21T08:10:00Z', '2026-12-21T08:11:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_processed_messages (company, connector, conversation, message_id, created_at)
                 VALUES ('acme', 'website', 'web_carol', 'm:1', '2026-12-21T08:10:00Z')",
                [],
            )
            .unwrap();

            // Bob on acme (unrelated website visitor — must survive all erasures)
            tx.execute(
                "INSERT INTO website_chat_conversations
                     (id, company, connector, token_hash, origin, created_at, last_seen_at)
                 VALUES ('web_bob', 'acme', 'website', X'3333333333333333333333333333333333333333333333333333333333333333', 'https://acme.example.test', '2026-12-21T08:15:00Z', '2026-12-21T08:16:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO website_chat_messages (conversation, author, client_id, body, created_at)
                 VALUES ('web_bob', 'visitor', 'b1', 'BOB_UNRELATED_WEB_MSG', '2026-12-21T08:15:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_channels
                     (channel_ref, company, connector, conversation, sender_id, state, verified_email, verified_at, created_at, updated_at)
                 VALUES ('hdch_web_bob', 'acme', 'website', 'web_bob', 'visitor:web_bob', 'verified', 'bob@example.test', '2026-12-21T08:15:00Z', '2026-12-21T08:15:00Z', '2026-12-21T08:16:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_processed_messages (company, connector, conversation, message_id, created_at)
                 VALUES ('acme', 'website', 'web_bob', 'm:1', '2026-12-21T08:15:00Z')",
                [],
            )
            .unwrap();

            // Control company other-co with the SAME email address as Alice
            tx.execute(
                "INSERT INTO website_chat_conversations
                     (id, company, connector, token_hash, origin, created_at, last_seen_at)
                 VALUES ('web_other', 'other-co', 'website', X'4444444444444444444444444444444444444444444444444444444444444444', 'https://other.example.test', '2026-12-21T08:20:00Z', '2026-12-21T08:21:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO website_chat_messages (conversation, author, client_id, body, created_at)
                 VALUES ('web_other', 'visitor', 'o1', 'OTHER_CO_ALICE_STAY_INTACT', '2026-12-21T08:20:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_channels
                     (channel_ref, company, connector, conversation, sender_id, state, verified_email, verified_at, created_at, updated_at)
                 VALUES ('hdch_web_other', 'other-co', 'website', 'web_other', 'visitor:web_other', 'verified', 'alice@example.test', '2026-12-21T08:20:00Z', '2026-12-21T08:20:00Z', '2026-12-21T08:21:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_processed_messages (company, connector, conversation, message_id, created_at)
                 VALUES ('other-co', 'website', 'web_other', 'm:1', '2026-12-21T08:20:00Z')",
                [],
            )
            .unwrap();

            // Shared multi-sender room on acme to verify marker preservation until last sender is erased
            tx.execute(
                "INSERT INTO helpdesk_channels
                     (channel_ref, company, connector, conversation, sender_id, state, created_at, updated_at)
                 VALUES
                   ('hdch_shared_1', 'acme', 'chat_a', 'room_shared', 'u_erase', 'awaiting_human', '2026-12-21T08:30:00Z', '2026-12-21T08:30:00Z'),
                   ('hdch_shared_2', 'acme', 'chat_a', 'room_shared', 'u_keep', 'awaiting_human', '2026-12-21T08:30:00Z', '2026-12-21T08:30:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_processed_messages (company, connector, conversation, message_id, created_at)
                 VALUES ('acme', 'chat_a', 'room_shared', 'm:9', '2026-12-21T08:30:00Z')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    // 1. Export by email for acme includes the verified channel AND its full website
    //    transcript (pre-verification message, notice, and reply), never token_hash,
    //    and never Bob's or other-co's records.
    let export_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "export",
                "--company",
                "acme",
                "--email",
                "alice@example.test",
                "--json",
            ],
        )
        .success();
    let export_json: serde_json::Value =
        serde_json::from_slice(&export_out.get_output().stdout).unwrap();
    assert_eq!(export_json["channels"].as_array().unwrap().len(), 1);
    assert_eq!(
        export_json["website_conversations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(export_json["website_conversations"][0]["id"], "web_alice");
    assert!(
        export_json["website_conversations"][0]
            .get("token_hash")
            .is_none()
    );
    let web_msgs = export_json["website_messages"].as_array().unwrap();
    assert_eq!(web_msgs.len(), 3);
    assert_eq!(web_msgs[0]["body"], "PRE_VERIFY_WEB_ALICE_MSG");
    assert_eq!(web_msgs[1]["body"], "EMAIL_WALL_NOTICE_ALICE");
    assert_eq!(web_msgs[2]["body"], "POST_VERIFY_WEB_ALICE_REPLY");

    // 2. Erase by email removes Alice's channel, website session, all 3 transcript rows,
    //    both processed-message markers, and daily usage, and vacuums/wipes raw bytes.
    let erase_email_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "erase",
                "--company",
                "acme",
                "--email",
                "ALICE@EXAMPLE.TEST",
                "--json",
            ],
        )
        .success();
    let erase_email: serde_json::Value =
        serde_json::from_slice(&erase_email_out.get_output().stdout).unwrap();
    assert_eq!(erase_email["channels_deleted"], 1);
    assert_eq!(erase_email["website_conversations_deleted"], 1);
    assert_eq!(erase_email["website_messages_deleted"], 3);
    assert_eq!(erase_email["processed_messages_deleted"], 2);
    assert_eq!(erase_email["daily_usage_deleted"], 1);
    assert_eq!(erase_email["vacuumed"], true);

    // 3. Erase by channel removes Carol's unverified channel, website session, both
    //    transcript rows (including pre-verification content), and processed-message marker.
    let erase_ch_out = env
        .run(
            env.home(),
            [
                "helpdesk",
                "erase",
                "--company",
                "acme",
                "--channel",
                "hdch_web_carol",
                "--json",
            ],
        )
        .success();
    let erase_ch: serde_json::Value =
        serde_json::from_slice(&erase_ch_out.get_output().stdout).unwrap();
    assert_eq!(erase_ch["channels_deleted"], 1);
    assert_eq!(erase_ch["website_conversations_deleted"], 1);
    assert_eq!(erase_ch["website_messages_deleted"], 2);
    assert_eq!(erase_ch["processed_messages_deleted"], 1);
    assert_eq!(erase_ch["vacuumed"], true);

    // 4. Shared multi-sender room preserves processed-message markers until last sender is erased.
    let erase_shared_1: serde_json::Value = serde_json::from_slice(
        &env.run(
            env.home(),
            [
                "helpdesk",
                "erase",
                "--company",
                "acme",
                "--channel",
                "hdch_shared_1",
                "--json",
            ],
        )
        .success()
        .get_output()
        .stdout,
    )
    .unwrap();
    assert_eq!(erase_shared_1["channels_deleted"], 1);
    assert_eq!(erase_shared_1["processed_messages_deleted"], 0);

    let erase_shared_2: serde_json::Value = serde_json::from_slice(
        &env.run(
            env.home(),
            [
                "helpdesk",
                "erase",
                "--company",
                "acme",
                "--channel",
                "hdch_shared_2",
                "--json",
            ],
        )
        .success()
        .get_output()
        .stdout,
    )
    .unwrap();
    assert_eq!(erase_shared_2["channels_deleted"], 1);
    assert_eq!(erase_shared_2["processed_messages_deleted"], 1);

    // 5. Verify raw byte reclamation in state/helpdesk.db and helpdesk.db-wal.
    assert!(!home.state_db_file().exists());
    let db_bytes = std::fs::read(home.helpdesk_db_file()).unwrap();
    for erased_marker in [
        b"PRE_VERIFY_WEB_ALICE_MSG".as_slice(),
        b"EMAIL_WALL_NOTICE_ALICE".as_slice(),
        b"POST_VERIFY_WEB_ALICE_REPLY".as_slice(),
        b"PRE_VERIFY_WEB_CAROL_MSG".as_slice(),
        b"OWNER_NOTIFIED_CAROL_REPLY".as_slice(),
        b"web_alice".as_slice(),
        b"web_carol".as_slice(),
        b"hdch_web_alice".as_slice(),
        b"hdch_web_carol".as_slice(),
    ] {
        assert!(
            !db_bytes
                .windows(erased_marker.len())
                .any(|w| w == erased_marker),
            "erased marker {:?} lingered in state/helpdesk.db",
            String::from_utf8_lossy(erased_marker)
        );
    }
    let wal_path = home.state_dir().join("helpdesk.db-wal");
    if wal_path.exists() {
        let wal_bytes = std::fs::read(&wal_path).unwrap();
        for erased_marker in [
            b"PRE_VERIFY_WEB_ALICE_MSG".as_slice(),
            b"PRE_VERIFY_WEB_CAROL_MSG".as_slice(),
        ] {
            assert!(
                !wal_bytes
                    .windows(erased_marker.len())
                    .any(|w| w == erased_marker),
                "erased marker {:?} lingered in helpdesk.db-wal",
                String::from_utf8_lossy(erased_marker)
            );
        }
    }

    // 6. Verify unrelated acme visitor (Bob) and control company (other-co) remain intact,
    //    including their website sessions, transcript messages, and processed-message markers.
    let bob_export: serde_json::Value = serde_json::from_slice(
        &env.run(
            env.home(),
            [
                "helpdesk",
                "export",
                "--company",
                "acme",
                "--email",
                "bob@example.test",
                "--json",
            ],
        )
        .success()
        .get_output()
        .stdout,
    )
    .unwrap();
    assert_eq!(
        bob_export["website_conversations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        bob_export["website_messages"][0]["body"],
        "BOB_UNRELATED_WEB_MSG"
    );

    let other_export: serde_json::Value = serde_json::from_slice(
        &env.run(
            env.home(),
            [
                "helpdesk",
                "export",
                "--company",
                "other-co",
                "--email",
                "alice@example.test",
                "--json",
            ],
        )
        .success()
        .get_output()
        .stdout,
    )
    .unwrap();
    assert_eq!(
        other_export["website_conversations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        other_export["website_messages"][0]["body"],
        "OTHER_CO_ALICE_STAY_INTACT"
    );

    let db = StoreDb::open(&helpdesk_store(&home)).unwrap();
    let remaining_markers: Vec<(String, String)> = {
        let mut stmt = db
            .conn()
            .prepare("SELECT company, conversation FROM helpdesk_processed_messages ORDER BY company, conversation")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0).unwrap(), r.get(1).unwrap())))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(
        remaining_markers,
        vec![
            ("acme".to_owned(), "web_bob".to_owned()),
            ("other-co".to_owned(), "web_other".to_owned()),
        ]
    );
}
