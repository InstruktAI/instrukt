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
