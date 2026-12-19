BEGIN;
CREATE TEMP TABLE probe(id int PRIMARY KEY);
INSERT INTO probe VALUES (1);
DO $$ BEGIN
  BEGIN
    INSERT INTO probe VALUES (1);
    RAISE EXCEPTION 'expected unique violation';
  EXCEPTION WHEN unique_violation THEN NULL;
  END;
  IF (SELECT count(*) FROM probe) <> 1 THEN
    RAISE EXCEPTION 'failed to roll back duplicate insert';
  END IF;
END $$;
ROLLBACK;
