CREATE TABLE activity (
    sid text PRIMARY KEY REFERENCES sessions ON DELETE CASCADE,
    observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    size bigint NOT NULL CHECK (size >= 0)
);
CREATE TABLE fragments (
    sid text NOT NULL REFERENCES sessions ON DELETE CASCADE,
    byte_offset bigint NOT NULL CHECK (byte_offset >= 0),
    length integer NOT NULL CHECK (length BETWEEN 1 AND 8192),
    role text,
    terms tsvector NOT NULL,
    PRIMARY KEY (sid, byte_offset)
);
CREATE INDEX fragments_fts ON fragments USING gin (terms);
CREATE VIEW catalog AS SELECT s.sid, s.uid, a.handle AS author, s.provider AS source,
       r.canonical_ref AS repo, x.observed_at, x.size, t.started_at
FROM sessions s JOIN accounts a USING (uid) JOIN activity x USING (sid)
JOIN session_repository sr USING (sid) JOIN repositories r USING (rid)
LEFT JOIN session_time t USING (sid);
CREATE TABLE indexed (
    sid text PRIMARY KEY REFERENCES sessions ON DELETE CASCADE,
    through_offset bigint NOT NULL CHECK (through_offset >= 0)
);
