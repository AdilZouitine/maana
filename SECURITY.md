# Security

Report vulnerabilities privately to the repository owner via GitHub private
vulnerability reporting when available, or request a private contact without
disclosing details. Provide synthetic reproduction steps and affected versions.
Never send tokens, transcripts, host paths or formal artifacts. Revoke exposed
credentials. Review fixes with a maintainer and add a negative regression test.

Treat all submitted code as untrusted. Run private verification isolated from
credentials, with read-only input. A separate maintainer reviews the result.
Public jobs have read-only repository access, no persisted checkout credential,
no shared caches, no private verdict writer and no artifact upload.
