CREATE TABLE accounts (
    uid bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    handle text UNIQUE NOT NULL CHECK (handle ~ '^[a-z0-9][a-z0-9_.-]{0,62}$')
);
CREATE TABLE devices (
    did text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    uid bigint NOT NULL REFERENCES accounts ON DELETE CASCADE,
    credential_ref bytea UNIQUE NOT NULL CHECK (octet_length(credential_ref) = 32)
);
CREATE TABLE invitations (
    iid bytea PRIMARY KEY CHECK (octet_length(iid) = 32),
    uid bigint NOT NULL REFERENCES accounts ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE TABLE repositories (
    rid bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    canonical_ref text UNIQUE NOT NULL CHECK (length(canonical_ref) BETWEEN 1 AND 512)
);
CREATE TABLE sessions (
    sid text PRIMARY KEY DEFAULT gen_random_uuid()::text,
    uid bigint NOT NULL REFERENCES accounts ON DELETE CASCADE,
    provider text NOT NULL,
    native_id text NOT NULL CHECK (length(native_id) BETWEEN 1 AND 512),
    UNIQUE (uid, provider, native_id)
);
CREATE TABLE session_repository (
    sid text PRIMARY KEY REFERENCES sessions ON DELETE CASCADE,
    rid bigint NOT NULL REFERENCES repositories
);
CREATE TABLE chunks (
    sid text NOT NULL REFERENCES sessions ON DELETE CASCADE,
    byte_offset bigint NOT NULL CHECK (byte_offset >= 0),
    payload bytea NOT NULL CHECK (octet_length(payload) BETWEEN 1 AND 1048576),
    PRIMARY KEY (sid, byte_offset)
);
CREATE TABLE tombstones (
    uid bigint NOT NULL REFERENCES accounts ON DELETE CASCADE,
    provider text NOT NULL,
    native_id text NOT NULL,
    PRIMARY KEY (uid, provider, native_id)
);
CREATE TABLE session_time (
    sid text PRIMARY KEY REFERENCES sessions ON DELETE CASCADE,
    started_at timestamptz NOT NULL
);
