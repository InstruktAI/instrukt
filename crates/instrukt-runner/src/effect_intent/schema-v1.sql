CREATE TABLE external_effect_intents (
    system                TEXT NOT NULL,
    target                TEXT NOT NULL,
    kind                  TEXT NOT NULL,
    idempotency_key       TEXT NOT NULL,
    state                 TEXT NOT NULL CHECK (state IN ('pending', 'settled')),
    reconciliation_marker TEXT NOT NULL,
    target_surface        TEXT NOT NULL,
    scope_key             TEXT,
    metadata              TEXT,
    attempt_count         INTEGER NOT NULL CHECK (attempt_count >= 1),
    created_at            TEXT NOT NULL,
    last_attempt_at       TEXT NOT NULL,
    last_error            TEXT,
    settlement_source     TEXT CHECK (settlement_source IS NULL OR settlement_source IN ('direct', 'reconciled')),
    external_id           TEXT,
    receipt_metadata      TEXT,
    settled_at            TEXT,
    PRIMARY KEY (system, target, kind, idempotency_key),
    CHECK (
        (state = 'pending'
            AND settlement_source IS NULL
            AND external_id IS NULL
            AND receipt_metadata IS NULL
            AND settled_at IS NULL)
        OR
        (state = 'settled'
            AND settlement_source IS NOT NULL
            AND settled_at IS NOT NULL
            AND last_error IS NULL)
    )
);
CREATE INDEX external_effect_intents_pending
    ON external_effect_intents (system, target, kind, created_at)
    WHERE state = 'pending';
CREATE INDEX external_effect_intents_scope
    ON external_effect_intents (system, scope_key)
    WHERE scope_key IS NOT NULL;

CREATE TABLE external_effect_history (
    id                    INTEGER PRIMARY KEY,
    system                TEXT NOT NULL,
    target                TEXT NOT NULL,
    kind                  TEXT NOT NULL,
    idempotency_key       TEXT NOT NULL,
    reconciliation_marker TEXT NOT NULL,
    target_surface        TEXT NOT NULL,
    scope_key             TEXT,
    metadata              TEXT,
    attempt_count         INTEGER NOT NULL CHECK (attempt_count >= 1),
    created_at            TEXT NOT NULL,
    last_attempt_at       TEXT NOT NULL,
    last_error            TEXT,
    outcome               TEXT NOT NULL CHECK (outcome IN ('settled', 'cancelled')),
    settlement_source     TEXT CHECK (settlement_source IS NULL OR settlement_source IN ('direct', 'reconciled')),
    external_id           TEXT,
    receipt_metadata      TEXT,
    settled_at            TEXT,
    cancel_reason         TEXT,
    retired_at            TEXT NOT NULL,
    retired_at_ms         INTEGER NOT NULL,
    CHECK (
        (outcome = 'settled'
            AND settlement_source IS NOT NULL
            AND settled_at IS NOT NULL
            AND cancel_reason IS NULL)
        OR
        (outcome = 'cancelled'
            AND settlement_source IS NULL
            AND external_id IS NULL
            AND receipt_metadata IS NULL
            AND settled_at IS NULL
            AND cancel_reason IS NOT NULL)
    )
);
CREATE INDEX external_effect_history_retired_at
    ON external_effect_history (retired_at_ms, id);
CREATE INDEX external_effect_history_key
    ON external_effect_history (system, target, kind, idempotency_key, id);
