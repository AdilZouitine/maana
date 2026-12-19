# Merge decision (V00)

The public `required` job runs `python3 scripts/gate.py public` even after
a failed prerequisite. Actions supplies the JSON serialization of its direct
dependencies through `NEEDS`. Exactly the registered jobs must report
`success`. A skipped, cancelled, missing, malformed or unknown result blocks.
If the aggregator itself cannot run, its absence must block landing too.
Require its successful check from the expected workflow on the protected
branch. Review workflow and policy changes independently, including any
condition that could skip the aggregator.

## Exact diffs

Check out the PR event head by full SHA with both commits available. From a
clean checkout run

```sh
python3 scripts/gate.py diff "$BASE_SHA" "$HEAD_SHA" > "$RUNNER_TEMP/patch.diff"
```

Abort on nonzero exit before reading the patch. Use the event base and head
for each PR, including ghstack base branches. Comparing the two trees directly
avoids reintroducing lower patches after a history rewrite. Before landing,
repeat the cumulative checks using current main as base and the approved
stack tip as head. Verify every prefix independently. Discard old results
after a base movement, rebase or change to the integration candidate.

## Manual maintainer gate

Until a trusted status integration exists, require independent maintainer
approval on every prefix. Run private verification outside Git in isolation
without credentials. A separate reviewer checks assumptions, mutants, code
correspondence and unresolved obligations. Only that trusted role may record
`mana/formal-review` as successful. Never forward proof files or logs to CI.

Immediately before landing, the coordinator obtains current full SHAs from
the hosting service and verifies the latest successful public run for this
exact pair, workflow and repository. Obtain the latest private decision
directly from the reviewer. Reject ambiguous identity, pending reruns, missing
or superseded results. Record the authenticated decisions in a private file
outside all checkouts, preserving the original SHAs from each decision.
The file format uses these fields, with placeholders for full commit IDs.

```json
{
  "required": {"base":"<base>", "head":"<head>", "result":"success"},
  "mana/formal-review": {"base":"<base>", "head":"<head>", "result":"success"}
}
```

Use a trusted copy of the checker outside the candidate checkout.

```sh
python3 -I scripts/gate.py land "$CURRENT_BASE" "$CURRENT_HEAD" "$PRIVATE_DECISION"
```

This command checks the supplied snapshot and performs no merge. It cannot
authenticate the records or lock remote refs. Stop on any error or ref change.
Reconfirm the pair and protection status at land time. Without this review,
public success alone leaves the gate closed.

## Verification scope

The private Lean argument covers the pure decision on a list of required
observations. Each public job belongs to a single Actions run tied to the
event pair. Each offline decision carries its own pair. The public tests
exhaust the Boolean job outcomes, exercise concrete error states per job,
enumerate review combinations and compare synthetic Git trees. Authentication,
workflow scheduling and the host's enforcement of required checks need
separate live verification.
