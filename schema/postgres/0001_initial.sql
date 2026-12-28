-- Review draft for PostgreSQL 15+. Apply once to an empty database, never on app startup.
BEGIN;
CREATE SCHEMA mail;
SET LOCAL search_path = mail, pg_catalog;

-- Preserve the current account-wide UID sequence, including across folder moves.
CREATE TABLE accounts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    display_name text NOT NULL,
    password_hash text NOT NULL,
    auth_version text NOT NULL,
    is_admin boolean NOT NULL DEFAULT false,
    disabled boolean NOT NULL DEFAULT false,
    quota_bytes bigint NOT NULL CHECK (quota_bytes > 0),
    used_bytes bigint NOT NULL DEFAULT 0 CHECK (used_bytes BETWEEN 0 AND quota_bytes),
    message_count bigint NOT NULL DEFAULT 0 CHECK (message_count >= 0),
    uid_validity bigint NOT NULL CHECK (uid_validity BETWEEN 1 AND 4294967295),
    next_uid bigint NOT NULL DEFAULT 1 CHECK (next_uid BETWEEN 1 AND 4294967296)
);

-- Primary and alias names share a single canonical namespace.
CREATE TABLE account_names (
    name text PRIMARY KEY CHECK (name <> '' AND name = lower(name)),
    account_id bigint NOT NULL REFERENCES accounts ON DELETE CASCADE,
    is_primary boolean NOT NULL DEFAULT false
);
CREATE UNIQUE INDEX one_primary ON account_names (account_id) WHERE is_primary;
CREATE INDEX account_names_owner ON account_names (account_id);

CREATE TABLE mailboxes (
    account_id bigint NOT NULL REFERENCES accounts ON DELETE CASCADE,
    id bigint GENERATED ALWAYS AS IDENTITY,
    name text NOT NULL CHECK (name <> ''),
    highest_modseq bigint NOT NULL DEFAULT 0 CHECK (highest_modseq >= 0),
    PRIMARY KEY (account_id, id),
    UNIQUE (account_id, name)
);

-- Only committed objects can be referenced. Foreign keys prevent an object
-- from entering deletion while messages or queued jobs still reference it.
CREATE TABLE message_blobs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    object_key text NOT NULL UNIQUE,
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    size_bytes bigint NOT NULL CHECK (size_bytes >= 0),
    state text NOT NULL DEFAULT 'staged' CHECK (state IN ('staged', 'committed', 'deleting')),
    changed_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (id, state)
);
CREATE INDEX blob_cleanup ON message_blobs (changed_at) WHERE state <> 'committed';

CREATE TABLE mailbox_messages (
    account_id bigint NOT NULL,
    mailbox_id bigint NOT NULL,
    uid bigint NOT NULL CHECK (uid BETWEEN 1 AND 4294967295),
    modseq bigint NOT NULL CHECK (modseq > 0),
    flags smallint NOT NULL CHECK (flags BETWEEN 0 AND 255),
    received_at timestamptz NOT NULL,
    metadata jsonb NOT NULL CHECK (jsonb_typeof(metadata) = 'object'),
    blob_id bigint NOT NULL,
    blob_state text GENERATED ALWAYS AS ('committed'::text) STORED,
    PRIMARY KEY (account_id, uid),
    FOREIGN KEY (account_id, mailbox_id) REFERENCES mailboxes ON DELETE CASCADE,
    FOREIGN KEY (blob_id, blob_state) REFERENCES message_blobs (id, state)
);
CREATE INDEX mailbox_order ON mailbox_messages (account_id, mailbox_id, uid);
CREATE INDEX message_references ON mailbox_messages (blob_id);

CREATE TABLE mailbox_events (
    account_id bigint NOT NULL,
    mailbox_id bigint NOT NULL,
    modseq bigint NOT NULL CHECK (modseq > 0),
    uid bigint NOT NULL CHECK (uid BETWEEN 1 AND 4294967295),
    kind text NOT NULL CHECK (kind IN ('add', 'flags', 'remove')),
    PRIMARY KEY (account_id, mailbox_id, modseq, uid),
    FOREIGN KEY (account_id, mailbox_id) REFERENCES mailboxes ON DELETE CASCADE
);

CREATE TABLE sessions (
    token_digest bytea PRIMARY KEY CHECK (octet_length(token_digest) = 32),
    account_id bigint NOT NULL REFERENCES accounts ON DELETE CASCADE,
    auth_version text NOT NULL,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz
);
CREATE INDEX session_expiry ON sessions (expires_at);
CREATE INDEX session_owner ON sessions (account_id);

CREATE TABLE login_limits (
    scope_digest bytea PRIMARY KEY,
    attempts integer NOT NULL CHECK (attempts >= 0),
    expires_at timestamptz NOT NULL
);
CREATE INDEX limit_expiry ON login_limits (expires_at);

CREATE TABLE pop_leases (
    account_id bigint PRIMARY KEY REFERENCES accounts ON DELETE CASCADE,
    fence uuid NOT NULL,
    lease_until timestamptz NOT NULL
);

-- An internal operation key is reused across retries of the SAME operation.
-- Do not identify an SMTP transaction by content alone.
CREATE TABLE deliveries (
    id uuid PRIMARY KEY,
    request_digest bytea NOT NULL CHECK (octet_length(request_digest) = 32),
    queued_count integer NOT NULL CHECK (queued_count >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE delivery_jobs (
    id text PRIMARY KEY,
    delivery_id uuid NOT NULL REFERENCES deliveries,
    account_id bigint NOT NULL REFERENCES accounts,
    sender text NOT NULL,
    recipient text NOT NULL,
    blob_id bigint NOT NULL,
    blob_state text GENERATED ALWAYS AS ('committed'::text) STORED,
    tries integer NOT NULL DEFAULT 0 CHECK (tries >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    next_at timestamptz,
    last_error text CHECK (last_error IN ('temporary', 'permanent')),
    fence uuid,
    lease_until timestamptz,
    UNIQUE (delivery_id, recipient),
    FOREIGN KEY (blob_id, blob_state) REFERENCES message_blobs (id, state),
    CHECK ((fence IS NULL) = (lease_until IS NULL)),
    CHECK (next_at IS NOT NULL OR fence IS NULL)
);
CREATE INDEX due_jobs ON delivery_jobs (next_at, id) WHERE next_at IS NOT NULL;
CREATE INDEX job_references ON delivery_jobs (blob_id);
CREATE INDEX job_owner ON delivery_jobs (account_id);

-- Retain aggregate outcomes after removing a successful job, without response text.
CREATE TABLE delivery_attempts (
    fence uuid PRIMARY KEY,
    delivery_id uuid NOT NULL REFERENCES deliveries ON DELETE CASCADE,
    started_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    finished_at timestamptz,
    outcome text CHECK (outcome IN ('sent', 'temporary', 'permanent', 'unknown')),
    CHECK ((finished_at IS NULL) = (outcome IS NULL))
);
CREATE INDEX delivery_history ON delivery_attempts (delivery_id, started_at);
COMMIT;
