CREATE TABLE todos (
    id               TEXT PRIMARY KEY NOT NULL,
    project          TEXT NOT NULL,
    slug             TEXT NOT NULL,
    kind             TEXT NOT NULL,
    status           TEXT NOT NULL,
    created_at       TEXT NOT NULL,
    created_by       TEXT NOT NULL,
    human_involved   INTEGER,
    revision         INTEGER NOT NULL,
    group_id         TEXT,
    group_slug       TEXT,
    schedule         TEXT,
    catch_up         TEXT NOT NULL,
    retired_agent            TEXT,
    retired_tier         TEXT,
    claim_machine    TEXT,
    claim_session    TEXT,
    claim_at         TEXT,
    branch           TEXT,
    delivered_commit TEXT,
    delivered_at     TEXT,
    delivered_by     TEXT,
    removed_at       TEXT,
    removed_from     TEXT,
    removal          TEXT,
    sequence         INTEGER NOT NULL
, refreshed_at TEXT);
CREATE TABLE prerequisites (
    todo_id         TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
    prerequisite_id TEXT NOT NULL,
    slug            TEXT NOT NULL,
    PRIMARY KEY (todo_id, prerequisite_id)
);
CREATE TABLE artifacts (
    todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
    name    TEXT NOT NULL,
    address INTEGER,
    PRIMARY KEY (todo_id, name)
);
CREATE TABLE artifact_versions (
    todo_id      TEXT NOT NULL,
    name         TEXT NOT NULL,
    sequence     INTEGER NOT NULL,
    digest       TEXT NOT NULL,
    writer       TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    content      TEXT,
    derived_from TEXT NOT NULL,
    grounding    TEXT NOT NULL,
    remote       INTEGER,
    PRIMARY KEY (todo_id, sequence),
    FOREIGN KEY (todo_id, name) REFERENCES artifacts (todo_id, name) ON DELETE CASCADE
);
CREATE TABLE stamps (
    todo_id          TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
    sequence         INTEGER NOT NULL,
    fact             TEXT NOT NULL,
    at               TEXT NOT NULL,
    actor            TEXT NOT NULL,
    role             TEXT,
    model            TEXT,
    model_version    TEXT,
    model_provenance TEXT NOT NULL,
    eval_fingerprint TEXT,
    human_involved   INTEGER,
    evidence         TEXT NOT NULL, source_comment_key TEXT,
    PRIMARY KEY (todo_id, sequence)
);
CREATE TABLE reflections (
    todo_id           TEXT PRIMARY KEY NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
    issue_number      INTEGER,
    remote_revision   INTEGER,
    pending           INTEGER NOT NULL,
    failure           TEXT,
    pull_number       INTEGER,
    issue_id          INTEGER,
    etag              TEXT,
    pull_outstanding  TEXT,
    pull_closed       INTEGER NOT NULL,
    board             TEXT,
    board_item        TEXT,
    board_status      TEXT,
    board_failure     TEXT
, events_page INTEGER, events_last INTEGER, published_head TEXT, publication_outstanding TEXT, refusals TEXT NOT NULL DEFAULT '[]', reviews TEXT NOT NULL DEFAULT '[]', sign_off_reflected INTEGER NOT NULL DEFAULT 0, native_issue TEXT);
CREATE TABLE provider_deferrals (
    project TEXT PRIMARY KEY NOT NULL,
    until   TEXT NOT NULL
);
CREATE TABLE events (
    seq             INTEGER PRIMARY KEY NOT NULL,
    id              TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    project         TEXT,
    payload         TEXT NOT NULL,
    envelope        TEXT NOT NULL,
    idempotency_key TEXT UNIQUE,
    logged_at       TEXT NOT NULL,
    publication_scope TEXT CHECK (publication_scope IN ('local', 'cluster')),
    publication_state TEXT CHECK (publication_state IN ('pending', 'confirmed')),
    publication_failure TEXT
);
CREATE TABLE event_coordinates (
    source   TEXT NOT NULL,
    stream   TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    seq      INTEGER NOT NULL REFERENCES events (seq),
    PRIMARY KEY (source, stream, entry_id)
);
CREATE TABLE procedure_activations (
    event_id TEXT NOT NULL REFERENCES events (id),
    procedure TEXT NOT NULL,
    exact_home TEXT NOT NULL,
    envelope TEXT NOT NULL,
    declaration TEXT NOT NULL,
    accepted_at TEXT NOT NULL,
    state TEXT NOT NULL,
    failure TEXT, delivery_kind TEXT NOT NULL DEFAULT 'occurrence', subject TEXT, event_type TEXT,
    PRIMARY KEY (event_id, procedure, exact_home)
);
CREATE TABLE request_validators (
    project TEXT NOT NULL,
    request TEXT NOT NULL,
    etag    TEXT NOT NULL,
    body    TEXT NOT NULL,
    PRIMARY KEY (project, request)
);
CREATE TABLE poll_deferrals (
    project TEXT PRIMARY KEY NOT NULL,
    until   TEXT NOT NULL
, cause TEXT);
CREATE TABLE watched_refs (
    project     TEXT NOT NULL,
    remote      TEXT NOT NULL,
    ref         TEXT NOT NULL,
    revision    TEXT NOT NULL,
    observed_at TEXT NOT NULL,
    PRIMARY KEY (project, remote, ref)
);
CREATE TABLE executions (
    project        TEXT NOT NULL,
    todo_id        TEXT NOT NULL,
    role           TEXT NOT NULL,
    session        TEXT NOT NULL,
    workflow_state TEXT NOT NULL,
    recovery_sent  INTEGER NOT NULL,
    anomaly_raised INTEGER NOT NULL,
    PRIMARY KEY (project, todo_id, role)
);
CREATE TABLE standing_bindings (
    procedure TEXT NOT NULL,
    project   TEXT NOT NULL,
    session   TEXT NOT NULL,
    PRIMARY KEY (procedure, project)
);
CREATE TABLE standing_starts (
    procedure TEXT NOT NULL,
    project   TEXT NOT NULL,
    begun_at  TEXT NOT NULL,
    reported  INTEGER NOT NULL,
    PRIMARY KEY (procedure, project)
);
CREATE TABLE task_failures (
    project    TEXT NOT NULL,
    todo_id    TEXT NOT NULL,
    occurrence TEXT NOT NULL,
    session    TEXT,
    notified   INTEGER NOT NULL,
    PRIMARY KEY (project, todo_id)
);
CREATE TABLE wakeups (
    last_at TEXT NOT NULL
, last_sweep_at TEXT);
CREATE TABLE session_bindings (
 todo_id TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
 role TEXT NOT NULL, attempt INTEGER NOT NULL, runtime TEXT, semantic_key TEXT NOT NULL, display_title TEXT,
 session TEXT, worktree TEXT, branch TEXT, base_head TEXT,
 completion_sequence INTEGER, completed_head TEXT,
 failure_reason TEXT, failure_head TEXT, failure_workspace TEXT, failed_at TEXT,
 released_at TEXT,
 evidence TEXT NOT NULL,
 PRIMARY KEY(todo_id,role,attempt), UNIQUE(runtime,semantic_key)
);
CREATE TABLE runtime_key_locks (
 runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, project TEXT,
 owner TEXT, acquired_at TEXT NOT NULL, PRIMARY KEY(runtime,semantic_key)
);
CREATE TABLE runtime_bindings (
 runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, kind TEXT NOT NULL, project TEXT,
 subject TEXT NOT NULL, session TEXT NOT NULL, display_title TEXT, project_id TEXT, checkout TEXT NOT NULL,
 worktree TEXT, branch TEXT, base_head TEXT, accepted INTEGER NOT NULL, request TEXT, generation INTEGER NOT NULL DEFAULT 1, start_key TEXT, replaced_session TEXT, legacy_modes TEXT,
 PRIMARY KEY(runtime,semantic_key)
);
CREATE TABLE runtime_inputs (
 runtime TEXT NOT NULL, session TEXT NOT NULL, input_id TEXT NOT NULL,
 intent TEXT NOT NULL, content TEXT NOT NULL, state TEXT NOT NULL,
 kind TEXT NOT NULL, source_at TEXT, arrived_at TEXT NOT NULL, assignment TEXT,
 group_id TEXT, selected_content TEXT, waiting INTEGER NOT NULL DEFAULT 0, retry_blocked INTEGER NOT NULL DEFAULT 0,
 evidence_source TEXT, evidence_at TEXT, accepted_at TEXT, entered_run TEXT, replayed_run TEXT, watch_run INTEGER NOT NULL DEFAULT 1, failure TEXT, dispatch_command_id TEXT,
 PRIMARY KEY(runtime,session,input_id)
);
CREATE TABLE procedure_responsibilities (
 responsibility TEXT PRIMARY KEY NOT NULL, procedure TEXT NOT NULL, exact_home TEXT NOT NULL,
 subject TEXT, generation INTEGER NOT NULL, semantic_key TEXT NOT NULL UNIQUE,
 checkout TEXT NOT NULL, declaration TEXT NOT NULL, request TEXT NOT NULL,
 session TEXT, terminal TEXT, seen_position INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE procedure_generations (responsibility TEXT NOT NULL,generation INTEGER NOT NULL,semantic_key TEXT NOT NULL,session TEXT NOT NULL,declaration TEXT NOT NULL,request TEXT NOT NULL,terminal TEXT NOT NULL,PRIMARY KEY(responsibility,generation));
CREATE TABLE standing_deliveries (
 event_id TEXT NOT NULL, procedure TEXT NOT NULL, exact_home TEXT NOT NULL,
 responsibility TEXT NOT NULL, position INTEGER PRIMARY KEY AUTOINCREMENT,
 envelope TEXT NOT NULL, declaration TEXT NOT NULL, state TEXT NOT NULL,
 target TEXT, input_id TEXT, failure TEXT,
 UNIQUE(event_id,procedure,exact_home)
);
CREATE TABLE manual_standing_reservations (
 responsibility TEXT PRIMARY KEY, token TEXT NOT NULL UNIQUE, caller TEXT NOT NULL,
 home TEXT NOT NULL, declaration TEXT NOT NULL, request TEXT NOT NULL, session TEXT,
 retry_allowed INTEGER NOT NULL DEFAULT 0, no_start_reason TEXT
);
CREATE TABLE approval_attention (
 todo_id TEXT NOT NULL, decision_sequence INTEGER NOT NULL, content TEXT NOT NULL,
 target TEXT, input_id TEXT, state TEXT NOT NULL, failure TEXT,
 PRIMARY KEY(todo_id,decision_sequence)
);
CREATE TABLE github_label_actions (
 project TEXT NOT NULL, issue_number INTEGER NOT NULL, action_id INTEGER NOT NULL,
 todo_id TEXT NOT NULL, action TEXT NOT NULL, login TEXT NOT NULL,
 at TEXT NOT NULL, outcome TEXT NOT NULL, PRIMARY KEY(project,issue_number,action_id)
);
CREATE TABLE todo_aliases (todo_id TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE, slug TEXT NOT NULL, PRIMARY KEY(todo_id,slug));
CREATE TABLE agent_availability (
 agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL,
 status_until TEXT, reason TEXT, PRIMARY KEY(agent,model)
);
CREATE TABLE agent_quota (
 agent TEXT NOT NULL, model TEXT NOT NULL, status TEXT NOT NULL,
 status_until TEXT NOT NULL, reason TEXT NOT NULL, PRIMARY KEY(agent,model)
);
CREATE TABLE conversation_links (
 id TEXT PRIMARY KEY, source_identity TEXT NOT NULL,
 a TEXT NOT NULL, b TEXT NOT NULL, active INTEGER NOT NULL,
 failure TEXT
);
CREATE TABLE conversation_relay_positions (
 link TEXT NOT NULL REFERENCES conversation_links(id), source TEXT NOT NULL, target TEXT NOT NULL,
 position_json TEXT NOT NULL, seen_json TEXT NOT NULL, pending_json TEXT NOT NULL,
 delivered_turn TEXT, receipts_json TEXT NOT NULL DEFAULT '{}', failure TEXT,
 PRIMARY KEY(link,source)
);
CREATE TABLE project_boards (
    project TEXT PRIMARY KEY NOT NULL,
    board   TEXT NOT NULL
);
CREATE TABLE connected_conversations (
    company         TEXT NOT NULL,
    connector       TEXT NOT NULL,
    conversation    TEXT NOT NULL,
    semantic_key    TEXT NOT NULL,
    opening         TEXT,
    request         TEXT,
    session         TEXT,
    failure         TEXT, display_title TEXT, role TEXT NOT NULL DEFAULT 'company-agent', session_scope TEXT NOT NULL DEFAULT 'conversation', opening_conversation TEXT, needs_explicit_rollover INTEGER NOT NULL DEFAULT 0, turns_pruned INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (company, connector, conversation)
);
CREATE TABLE connector_states (
    company    TEXT NOT NULL,
    connector  TEXT NOT NULL,
    state      TEXT NOT NULL CHECK (state IN ('connecting', 'connected', 'failed', 'stopped')),
    failure    TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (company, connector)
);
CREATE TABLE runtime_generations (
            runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, generation INTEGER NOT NULL,
            session TEXT, request TEXT, project_id TEXT, checkout TEXT, worktree TEXT,
            branch TEXT, base_head TEXT, accepted INTEGER NOT NULL, display_title TEXT,
            start_key TEXT, replaced_session TEXT, legacy_evidence TEXT, legacy_modes TEXT,
            PRIMARY KEY(runtime,semantic_key,generation)
        );
CREATE TABLE mcp_registrations (
            return_id      TEXT PRIMARY KEY NOT NULL,
            company        TEXT,
            server         TEXT,
            host_client    TEXT,
            issuer         TEXT NOT NULL,
            declared       INTEGER NOT NULL,
            client_id      TEXT NOT NULL,
            client_secret  TEXT,
            secret_digest  TEXT,
            return_address TEXT NOT NULL,
            registered_at  TEXT NOT NULL,
            retired_at     TEXT
        , signed_return INTEGER CHECK (signed_return IN (0, 1)));
CREATE TABLE mcp_generations (
            company    TEXT NOT NULL,
            person     TEXT NOT NULL,
            server     TEXT NOT NULL,
            generation INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (company, person, server)
        );
CREATE TABLE mcp_logins (
            company        TEXT NOT NULL,
            person         TEXT NOT NULL,
            server         TEXT NOT NULL,
            resource       TEXT NOT NULL,
            subject        TEXT,
            return_id      TEXT NOT NULL,
            access_token   TEXT NOT NULL,
            expires_at     TEXT,
            checked        INTEGER NOT NULL DEFAULT 1,
            refresh_token  TEXT,
            scopes         TEXT,
            signed_in_at   TEXT NOT NULL,
            renewed_at     TEXT,
            renewing_until TEXT,
            PRIMARY KEY (company, person, server)
        );
CREATE TABLE mcp_sign_ins (
            state_digest   TEXT PRIMARY KEY NOT NULL,
            company        TEXT NOT NULL,
            person         TEXT NOT NULL,
            server         TEXT NOT NULL,
            return_id      TEXT NOT NULL,
            resource       TEXT NOT NULL,
            scopes         TEXT,
            generation     INTEGER NOT NULL,
            connector      TEXT NOT NULL,
            conversation   TEXT NOT NULL,
            message        TEXT NOT NULL,
            recipient      TEXT NOT NULL,
            code_verifier  TEXT,
            nonce          TEXT,
            link           TEXT,
            created_at     TEXT NOT NULL,
            expires_at     TEXT NOT NULL,
            state          TEXT NOT NULL CHECK (state IN ('open','exchanging','completed','declined','refused','failed','undelivered','expired','cancelled')),
            link_sent_at   TEXT,
            told_at        TEXT,
            closed_at      TEXT,
            failure        TEXT
        , issuer_proof TEXT CHECK (issuer_proof IN ('named_return', 'accepted', 'signed_return')), issuer TEXT, key_set TEXT, id_token_algorithms TEXT);
CREATE TABLE mcp_sign_in_waiters (
            state_digest   TEXT NOT NULL,
            waiter         TEXT NOT NULL,
            waiting_until  TEXT NOT NULL,
            PRIMARY KEY (state_digest, waiter)
        );
CREATE TABLE withdrawal_intents (
    todo_id     TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE,
    branch      TEXT,
    branch_head TEXT,
    worktrees   TEXT NOT NULL,
    workspace_path TEXT NOT NULL,
    workspace   TEXT NOT NULL CHECK (workspace IN ('absent', 'present', 'released')),
    branch_state TEXT NOT NULL DEFAULT 'pending'
        CHECK (branch_state IN ('pending', 'partial_marker', 'deleted')),
    started_at  TEXT NOT NULL
);
CREATE TABLE input_waits (
    project TEXT NOT NULL,
    todo_id TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
    session TEXT NOT NULL,
    wait    INTEGER NOT NULL,
    waiting INTEGER NOT NULL,
    PRIMARY KEY (project, todo_id, session)
);
CREATE TABLE attention_episodes (
    project   TEXT PRIMARY KEY,
    opened_by TEXT NOT NULL
);
CREATE TABLE agent_execution_capacity (
 runtime TEXT NOT NULL, instance TEXT NOT NULL, model TEXT NOT NULL,
 run_id TEXT NOT NULL, event_at TEXT NOT NULL, status_until TEXT, reason TEXT,
 PRIMARY KEY(runtime,instance,model)
);
CREATE TABLE worktree_submissions (
                 project       TEXT NOT NULL,
                 worktree      TEXT NOT NULL,
                 submission_id TEXT NOT NULL,
                 branch        TEXT NOT NULL,
                 head          TEXT NOT NULL,
                 session       TEXT,
                 submitted_at  TEXT NOT NULL,
                 PRIMARY KEY (project, worktree)
             );
CREATE TABLE github_mention_cursors (
             todo_id          TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
             scope_key        TEXT NOT NULL,
             target_number    INTEGER NOT NULL,
             last_comment_key TEXT NOT NULL,
             last_comment_at  TEXT NOT NULL,
             PRIMARY KEY (todo_id, scope_key)
         );
CREATE TABLE review_settlements (
             id         INTEGER PRIMARY KEY,
             project    TEXT NOT NULL,
             commit_id  TEXT NOT NULL,
             standing   TEXT NOT NULL CHECK (standing IN ('stands', 'handed_off', 'set_aside')),
             cause      TEXT,
             changed_at TEXT NOT NULL
         );
CREATE TABLE review_versions (
             settlement_id     INTEGER NOT NULL REFERENCES review_settlements (id) ON DELETE CASCADE,
             number            INTEGER NOT NULL,
             verdict           TEXT NOT NULL CHECK (verdict IN ('approve', 'needs_work')),
             name              TEXT NOT NULL,
             report            TEXT NOT NULL,
             reviewer          TEXT NOT NULL,
             entered_by        TEXT,
             base              TEXT NOT NULL,
             base_on_canonical INTEGER NOT NULL,
             request           INTEGER,
             unattributed      TEXT NOT NULL,
             moment            TEXT NOT NULL,
             recorded_at       TEXT NOT NULL,
             recorded_on       TEXT NOT NULL,
             PRIMARY KEY (settlement_id, number)
         );
CREATE TABLE review_exemptions (
             project       TEXT NOT NULL,
             commit_id     TEXT NOT NULL,
             basis         TEXT NOT NULL,
             declared_by   TEXT,
             names_session INTEGER NOT NULL,
             recorded_at   TEXT NOT NULL,
             recorded_on   TEXT NOT NULL,
             PRIMARY KEY (project, commit_id)
         );
CREATE TABLE review_derived_approvals (
             project      TEXT NOT NULL,
             candidate    TEXT NOT NULL,
             canonical    TEXT NOT NULL,
             coverage     TEXT NOT NULL,
             name         TEXT NOT NULL,
             moment       TEXT NOT NULL,
             recorded_at  TEXT NOT NULL,
             withdrawn_at TEXT,
             uncovered    TEXT,
             imported     INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (project, candidate)
         );
CREATE TABLE conversation_turns (
             company             TEXT NOT NULL,
             connector           TEXT NOT NULL,
             conversation        TEXT NOT NULL,
             message             TEXT NOT NULL,
             dispatch_command_id TEXT,
             attempt_status      TEXT NOT NULL CHECK (attempt_status IN ('dispatched', 'retry_pending', 'settled')),
             retry_count         INTEGER NOT NULL DEFAULT 0,
             boundary            TEXT,
             packet_ref          TEXT,
             sender              TEXT,
             sender_name         TEXT,
             sender_email        TEXT,
             sender_is_admin     INTEGER NOT NULL DEFAULT 0,
             is_direct           INTEGER NOT NULL DEFAULT 0,
             observed_run_id     TEXT,
             replied_at          TEXT,
             provider_post_id    TEXT,
             settled_at          TEXT,
             failure             TEXT,
             updated_at          TEXT NOT NULL, reply_reference TEXT,
             PRIMARY KEY (company, connector, conversation, message)
         );
CREATE TABLE connector_watermarks (
             company      TEXT NOT NULL,
             connector    TEXT NOT NULL,
             watermark_us INTEGER,
             failure      TEXT,
             updated_at   TEXT NOT NULL,
             PRIMARY KEY (company, connector)
         );
CREATE TABLE review_gates (
                 project      TEXT NOT NULL,
                 pull_request INTEGER NOT NULL,
                 cause        TEXT NOT NULL CHECK (cause IN ('owner_asked', 'owner_involved')),
                 asked_by     TEXT,
                 owner_actor  TEXT,
                 source_ref   TEXT NOT NULL,
                 head_commit  TEXT NOT NULL,
                 involved_at  TEXT NOT NULL,
                 todo_id      TEXT,
                 PRIMARY KEY (project, pull_request)
             );
CREATE TABLE review_owner_approvals (
                 id                 INTEGER PRIMARY KEY,
                 project            TEXT NOT NULL,
                 pull_request       INTEGER NOT NULL,
                 head_commit        TEXT NOT NULL,
                 owner_actor        TEXT NOT NULL,
                 source_kind        TEXT NOT NULL CHECK (source_kind IN ('native_review', 'comment_words', 'carried')),
                 source_ref         TEXT NOT NULL,
                 source_url         TEXT,
                 writers            TEXT NOT NULL,
                 decision_words     TEXT,
                 carried_from_head  TEXT,
                 carried_by_session TEXT,
                 recorded_at        TEXT NOT NULL,
                 UNIQUE (project, pull_request, head_commit)
             );
CREATE TABLE review_pull_heads (
                 project      TEXT NOT NULL,
                 pull_request INTEGER NOT NULL,
                 head_commit  TEXT NOT NULL,
                 todo_id      TEXT,
                 observed_at  TEXT NOT NULL,
                 PRIMARY KEY (project, pull_request, head_commit)
             );
CREATE TABLE review_input_cursors (
                 project          TEXT NOT NULL,
                 pull_request     INTEGER NOT NULL,
                 scope_key        TEXT NOT NULL,
                 last_comment_key TEXT NOT NULL,
                 last_comment_at  TEXT NOT NULL,
                 PRIMARY KEY (project, pull_request, scope_key)
             );
CREATE TABLE outside_call_counts (
                 hour_utc TEXT NOT NULL,
                 service  TEXT NOT NULL,
                 scope    TEXT NOT NULL,
                 resource TEXT NOT NULL,
                 caller   TEXT NOT NULL,
                 charged  INTEGER NOT NULL CHECK (charged IN (0, 1)),
                 count    INTEGER NOT NULL CHECK (count >= 0),
                 PRIMARY KEY (hour_utc, service, scope, resource, caller, charged)
             );
CREATE TABLE outside_allowance_marks (
                 service        TEXT NOT NULL,
                 scope          TEXT NOT NULL,
                 resource       TEXT NOT NULL,
                 reset_at       TEXT NOT NULL,
                 limit_total    INTEGER NOT NULL,
                 remaining      INTEGER NOT NULL,
                 trigger_caller TEXT NOT NULL,
                 marked_at      TEXT NOT NULL,
                 notified_at    TEXT,
                 PRIMARY KEY (service, scope, resource, reset_at)
             );
CREATE TABLE read_heads (
                 project      TEXT NOT NULL,
                 subject_kind TEXT NOT NULL CHECK (subject_kind IN ('candidate', 'canonical', 'dependency', 'proposal')),
                 subject_key  TEXT NOT NULL,
                 head         TEXT NOT NULL,
                 observed_at  TEXT NOT NULL,
                 PRIMARY KEY (project, subject_kind, subject_key)
             );
CREATE TABLE review_publications (
                 project            TEXT NOT NULL,
                 commit_id          TEXT NOT NULL,
                 destination_kind   TEXT NOT NULL CHECK (destination_kind IN ('status', 'pull_review')),
                 pull_request       INTEGER NOT NULL,
                 verdict            TEXT NOT NULL,
                 name               TEXT NOT NULL,
                 moment             TEXT NOT NULL,
                 status_state       TEXT,
                 status_description TEXT,
                 review_url         TEXT,
                 written_at         TEXT NOT NULL,
                 PRIMARY KEY (project, commit_id, destination_kind, pull_request)
             );
CREATE TABLE "holds" (
             todo_id        TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
             source         TEXT NOT NULL,
             reason         TEXT NOT NULL,
             needs_human    INTEGER NOT NULL CHECK (needs_human IN (0, 1)),
             needs_human_by TEXT NOT NULL,
             needs_human_at TEXT NOT NULL,
             set_by         TEXT NOT NULL,
             set_at         TEXT NOT NULL,
             released_at    TEXT,
             released_by    TEXT
         );
CREATE UNIQUE INDEX todos_live_slug ON todos (project, slug)
    WHERE status IN ('active', 'iceboxed', 'structural_holder');
CREATE INDEX todos_project ON todos (project);
CREATE INDEX events_pending_publications ON events (publication_scope, seq)
WHERE publication_state = 'pending';
CREATE UNIQUE INDEX runtime_input_waiting ON runtime_inputs(runtime,session) WHERE waiting=1;
CREATE UNIQUE INDEX conversation_link_pair ON conversation_links(a,b) WHERE active=1;
CREATE UNIQUE INDEX mcp_registrations_host_client
            ON mcp_registrations(host_client)
            WHERE host_client IS NOT NULL AND retired_at IS NULL;
CREATE UNIQUE INDEX mcp_registrations_company_server
            ON mcp_registrations(company, server, declared)
            WHERE company IS NOT NULL AND server IS NOT NULL AND retired_at IS NULL;
CREATE INDEX session_bindings_worktree ON session_bindings (worktree);
CREATE INDEX session_bindings_branch ON session_bindings (branch);
CREATE INDEX todos_branch ON todos (branch);
CREATE INDEX github_label_actions_todo ON github_label_actions (todo_id);
CREATE INDEX worktree_submissions_project ON worktree_submissions (project);
CREATE UNIQUE INDEX stamps_decision_source_key
            ON stamps (todo_id, source_comment_key)
          WHERE source_comment_key IS NOT NULL;
CREATE INDEX runtime_inputs_dispatch_command
            ON runtime_inputs (runtime, session, dispatch_command_id)
          WHERE dispatch_command_id IS NOT NULL;
CREATE INDEX runtime_inputs_github_mention_id
            ON runtime_inputs (input_id)
          WHERE kind = 'github_mention';
CREATE UNIQUE INDEX review_settlements_stands ON review_settlements (project, commit_id) WHERE standing = 'stands';
CREATE INDEX review_settlements_commit ON review_settlements (project, commit_id);
CREATE INDEX review_versions_name ON review_versions (name);
CREATE INDEX events_name_project ON events (name, project);
CREATE INDEX conversation_turns_dispatch
             ON conversation_turns (company, connector, dispatch_command_id)
             WHERE dispatch_command_id IS NOT NULL;
CREATE INDEX conversation_turns_settled
             ON conversation_turns (settled_at)
             WHERE settled_at IS NOT NULL;
CREATE INDEX review_pull_heads_head
                 ON review_pull_heads (project, head_commit);
CREATE INDEX review_pull_heads_todo
                 ON review_pull_heads (project, todo_id)
                 WHERE todo_id IS NOT NULL;
CREATE UNIQUE INDEX holds_current ON holds (todo_id) WHERE released_at IS NULL;
CREATE INDEX holds_todo ON holds (todo_id);
