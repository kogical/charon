CREATE TABLE preferences (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE client_versions (
    slot TEXT PRIMARY KEY NOT NULL,
    upload TEXT NOT NULL,
    seen_at INTEGER NOT NULL
);

CREATE TABLE accounts (
    user_id INTEGER PRIMARY KEY NOT NULL,
    username TEXT NOT NULL,
    display_name TEXT NOT NULL,
    validated_at INTEGER NOT NULL,
    is_active INTEGER NOT NULL DEFAULT 0
);
