CREATE TABLE lineage (
    singleton boolean PRIMARY KEY CHECK (singleton),
    identifier text NOT NULL DEFAULT gen_random_uuid()::text
);
INSERT INTO lineage(singleton) VALUES(true);
CREATE TABLE admission (
    singleton boolean PRIMARY KEY CHECK (singleton)
);
INSERT INTO admission VALUES(true);
