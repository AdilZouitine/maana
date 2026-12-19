\set ON_ERROR_STOP on
BEGIN;
SET LOCAL search_path = pg_catalog, public, pg_temp;
SET LOCAL lock_timeout = '5s';

CREATE TEMP TABLE expected (
    relation text PRIMARY KEY,
    columns text NOT NULL,
    constraints text[] NOT NULL
) ON COMMIT DROP;

INSERT INTO expected VALUES
('accounts','uid:int8,handle:text', ARRAY[
    'PRIMARY KEY (uid)', 'UNIQUE (handle)',
    $c$CHECK ((handle ~ '^[a-z0-9][a-z0-9_.-]{0,62}$'::text))$c$]),
('devices','did:text,uid:int8,credential_ref:bytea', ARRAY[
    'PRIMARY KEY (did)', 'UNIQUE (credential_ref)',
    'CHECK ((octet_length(credential_ref) = 32))',
    'FOREIGN KEY (uid) REFERENCES accounts(uid) ON DELETE CASCADE']),
('invitations','iid:bytea,uid:int8,expires_at:timestamptz', ARRAY[
    'PRIMARY KEY (iid)', 'CHECK ((octet_length(iid) = 32))',
    'FOREIGN KEY (uid) REFERENCES accounts(uid) ON DELETE CASCADE']),
('repositories','rid:int8,canonical_ref:text', ARRAY[
    'PRIMARY KEY (rid)', 'UNIQUE (canonical_ref)',
    'CHECK (((length(canonical_ref) >= 1) AND (length(canonical_ref) <= 512)))']),
('sessions','sid:text,uid:int8,provider:text,native_id:text', ARRAY[
    'PRIMARY KEY (sid)', 'UNIQUE (uid, provider, native_id)',
    'CHECK (((length(native_id) >= 1) AND (length(native_id) <= 512)))',
    'FOREIGN KEY (uid) REFERENCES accounts(uid) ON DELETE CASCADE']),
('session_repository','sid:text,rid:int8', ARRAY[
    'PRIMARY KEY (sid)', 'FOREIGN KEY (rid) REFERENCES repositories(rid)',
    'FOREIGN KEY (sid) REFERENCES sessions(sid) ON DELETE CASCADE']),
('chunks','sid:text,byte_offset:int8,payload:bytea', ARRAY[
    'PRIMARY KEY (sid, byte_offset)', 'CHECK ((byte_offset >= 0))',
    'CHECK (((octet_length(payload) >= 1) AND (octet_length(payload) <= 1048576)))',
    'FOREIGN KEY (sid) REFERENCES sessions(sid) ON DELETE CASCADE']),
('tombstones','uid:int8,provider:text,native_id:text', ARRAY[
    'PRIMARY KEY (uid, provider, native_id)',
    'FOREIGN KEY (uid) REFERENCES accounts(uid) ON DELETE CASCADE']),
('session_time','sid:text,started_at:timestamptz', ARRAY[
    'PRIMARY KEY (sid)', 'FOREIGN KEY (sid) REFERENCES sessions(sid) ON DELETE CASCADE']),
('activity','sid:text,observed_at:timestamptz,size:int8', ARRAY[
    'PRIMARY KEY (sid)', 'CHECK ((size >= 0))',
    'FOREIGN KEY (sid) REFERENCES sessions(sid) ON DELETE CASCADE']),
('indexed','sid:text,through_offset:int8', ARRAY[
    'PRIMARY KEY (sid)', 'CHECK ((through_offset >= 0))',
    'FOREIGN KEY (sid) REFERENCES sessions(sid) ON DELETE CASCADE']),
('fragments','sid:text,byte_offset:int8,length:int4,role:text?,terms:tsvector', ARRAY[
    'PRIMARY KEY (sid, byte_offset)', 'CHECK ((byte_offset >= 0))',
    'CHECK (((length >= 1) AND (length <= 8192)))',
    'FOREIGN KEY (sid) REFERENCES sessions(sid) ON DELETE CASCADE']),
('lineage','singleton:bool,identifier:text', ARRAY['PRIMARY KEY (singleton)', 'CHECK (singleton)']),
('admission','singleton:bool', ARRAY['PRIMARY KEY (singleton)', 'CHECK (singleton)']);

DO $catalog$
DECLARE
    spec record;
    actual_columns text;
    actual_constraints text[];
BEGIN
    FOR spec IN SELECT * FROM expected LOOP
        SELECT string_agg(a.attname || ':' || t.typname ||
            CASE WHEN a.attnotnull THEN '' ELSE '?' END ||
            CASE WHEN t.typnamespace='pg_catalog'::regnamespace
                AND a.attcollation=t.typcollation AND a.atttypmod=-1
                THEN '' ELSE '!' END, ',' ORDER BY a.attnum)
          INTO actual_columns
          FROM pg_attribute a JOIN pg_type t ON a.atttypid=t.oid
         WHERE a.attrelid=('public.' || spec.relation)::regclass
           AND a.attnum > 0 AND NOT a.attisdropped;
        IF actual_columns IS DISTINCT FROM spec.columns THEN
            RAISE EXCEPTION 'column type, collation or nullability drift in %', spec.relation;
        END IF;
        SELECT array_agg(pg_get_constraintdef(oid) ORDER BY pg_get_constraintdef(oid))
          INTO actual_constraints FROM pg_constraint
         WHERE conrelid=('public.' || spec.relation)::regclass
           AND contype <> 'n';
        IF actual_constraints IS DISTINCT FROM ARRAY(SELECT unnest(spec.constraints) ORDER BY 1)
        THEN RAISE EXCEPTION 'constraint drift in %', spec.relation;
        END IF;
    END LOOP;

    IF EXISTS (
        SELECT FROM pg_index i JOIN expected e ON i.indrelid=('public.' || e.relation)::regclass
        WHERE NOT i.indisvalid OR NOT i.indisready OR i.indpred IS NOT NULL
           OR i.indexprs IS NOT NULL OR (i.indisunique AND NOT EXISTS (
               SELECT FROM pg_constraint c WHERE c.conindid=i.indexrelid AND c.contype IN ('p','u')))
    ) THEN RAISE EXCEPTION 'invalid, partial, expression or extra unique index'; END IF;

    IF NOT EXISTS (
        SELECT FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid
        JOIN pg_am m ON m.oid=c.relam
        WHERE i.indrelid='public.fragments'::regclass AND m.amname='gin'
          AND i.indnatts=1 AND pg_get_indexdef(i.indexrelid,1,false)='terms'
    ) THEN RAISE EXCEPTION 'missing GIN index on terms'; END IF;
END
$catalog$;

-- Exercise the migrated tables under rollback, without advancing identity sequences.
DO $storage$
DECLARE
    owner_id bigint := -pg_backend_pid();
    session_id text := gen_random_uuid()::text;
    payload_bytes bytea := decode('000aff', 'hex');
BEGIN
    INSERT INTO accounts(uid,handle) OVERRIDING SYSTEM VALUE VALUES (owner_id,session_id);
    INSERT INTO sessions VALUES (session_id,owner_id,'codex','sample');
    INSERT INTO chunks VALUES (session_id,0,payload_bytes);
    BEGIN
        INSERT INTO sessions(uid,provider,native_id) VALUES (owner_id,'codex','sample');
        RAISE EXCEPTION 'duplicate source identity accepted';
    EXCEPTION WHEN unique_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO chunks VALUES (session_id,3,''::bytea);
        RAISE EXCEPTION 'empty payload accepted';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO chunks VALUES (session_id,0,decode('01','hex'));
        RAISE EXCEPTION 'offset collision accepted';
    EXCEPTION WHEN unique_violation THEN NULL;
    END;
    IF (SELECT payload FROM chunks WHERE sid=session_id) IS DISTINCT FROM payload_bytes
        THEN RAISE EXCEPTION 'payload changed'; END IF;
    DELETE FROM accounts WHERE uid=owner_id;
    IF EXISTS (SELECT FROM chunks WHERE sid=session_id)
        THEN RAISE EXCEPTION 'purge did not cascade'; END IF;
    BEGIN
        INSERT INTO chunks VALUES (session_id,0,payload_bytes);
        RAISE EXCEPTION 'orphaned chunk accepted';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
END
$storage$;

-- Counterexamples use synthetic data only. Repeated observations alone cannot
-- establish a business dependency. These fixtures assert the stated dependencies.
CREATE TEMP TABLE bad_chunks (
    sid int, byte_offset int, handle text NOT NULL, PRIMARY KEY (sid, byte_offset)
);
INSERT INTO bad_chunks VALUES (1,0,'a'),(1,1,'a'),(2,0,'b'),(2,1,'b');
CREATE TEMP TABLE bad_tags (
    sid int, device int, tag int, PRIMARY KEY (sid,device,tag)
);
INSERT INTO bad_tags SELECT s,d,t FROM generate_series(1,2) s,
    generate_series(1,2) d, generate_series(1,2) t;

DO $dependencies$
BEGIN
    IF EXISTS (SELECT FROM bad_chunks GROUP BY sid HAVING count(DISTINCT handle)>1)
       OR NOT EXISTS (SELECT FROM bad_chunks GROUP BY sid HAVING count(*)>1)
    THEN RAISE EXCEPTION 'missing partial dependency sid -> handle'; END IF;

    -- Each pair admits multiple values of the remaining attribute, ruling out
    -- any nontrivial functional dependency on this three-attribute example.
    IF EXISTS (SELECT FROM bad_tags GROUP BY sid,device HAVING count(DISTINCT tag)<2)
       OR EXISTS (SELECT FROM bad_tags GROUP BY sid,tag HAVING count(DISTINCT device)<2)
       OR EXISTS (SELECT FROM bad_tags GROUP BY device,tag HAVING count(DISTINCT sid)<2)
       OR NOT EXISTS (SELECT FROM bad_tags GROUP BY sid HAVING count(*)>1)
    THEN RAISE EXCEPTION 'multi-value fixture has an unintended functional dependency'; END IF;

    -- The exchange condition must hold for all pairs with the same sid.
    IF EXISTS (SELECT a.sid,a.device,b.tag FROM bad_tags a JOIN bad_tags b USING (sid)
               EXCEPT SELECT * FROM bad_tags)
    THEN RAISE EXCEPTION 'missing independent device and tag choices'; END IF;
    DELETE FROM bad_tags WHERE sid=1 AND device=1 AND tag=1;
    IF NOT EXISTS (SELECT a.sid,a.device,b.tag FROM bad_tags a JOIN bad_tags b USING (sid)
                   EXCEPT SELECT * FROM bad_tags)
    THEN RAISE EXCEPTION 'exchange test missed a broken dependency'; END IF;
END
$dependencies$;
ROLLBACK;
