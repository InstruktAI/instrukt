CREATE TABLE github_mention_surfaces (
    project       TEXT NOT NULL,
    todo_id       TEXT NOT NULL,
    surface_kind  TEXT NOT NULL,
    target_number INTEGER NOT NULL,
    etag          TEXT,
    since_ts      TEXT,
    updated_at    TEXT NOT NULL,
    PRIMARY KEY (project, todo_id, surface_kind, target_number)
);

CREATE TABLE github_mentions_seen (
    project            TEXT NOT NULL,
    todo_id            TEXT NOT NULL,
    comment_key        TEXT NOT NULL,
    target_number      INTEGER NOT NULL,
    thread_key         TEXT NOT NULL,
    outcome            TEXT NOT NULL,
    comment_created_at TEXT NOT NULL,
    recorded_at        TEXT NOT NULL,
    PRIMARY KEY (project, todo_id, comment_key)
);

CREATE TABLE github_mention_cursors (
    project          TEXT NOT NULL,
    todo_id          TEXT NOT NULL,
    thread_key       TEXT NOT NULL,
    last_comment_key TEXT NOT NULL,
    last_comment_at  TEXT NOT NULL,
    updated_at       TEXT NOT NULL,
    PRIMARY KEY (project, todo_id, thread_key)
);
