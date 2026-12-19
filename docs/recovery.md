# Restore a Maana backup

Use a trusted operator machine with the Maana server binary and matching
PostgreSQL client tools on PATH. Set DATABASE_URL securely for the primary.
Use a dedicated database with the public schema. Restrict access to all output.
A snapshot includes unredacted transcripts and remains sensitive after deletion.

1. Run `maana-server backup /private/backup-1` with a fresh directory.
2. At cutover, stop the old server and all writers. Export the **current**
   withdrawals from the original database with
   `maana-server withdrawals /private/latest.json`. Protect this file
   independently of the snapshot. Never resume writes to the former primary.
3. Switch DATABASE_URL to a fresh empty database. Keep API traffic disabled.
   Run `maana-server restore /private/backup-1 --yes`. The resulting database
   refuses service and invitations.
4. Verify the export's provenance and freshness. Run
   `maana-server recover /private/latest.json --yes` and then
   `maana-server serve`. Recovery discards all old devices and invitations,
   removes purged accounts, reapplies session withdrawals and rotates the
   database identity. Issue fresh invitations for the surviving accounts.

Only use backups produced by the Maana command. Ordinary database copies
may contain the live admission flag. Recovery checks the database identity
but cannot authenticate a file or detect a stale export from the same
primary. **If a complete current withdrawal export is unavailable, leave
the restored database closed.** Never use a snapshot as its own withdrawal
source. Writes after the snapshot, including new accounts, are lost.
