# Security policy

Hearsmith runs an elevated helper on demand and updates itself, so security
reports matter.

Please report vulnerabilities privately through
[GitHub security advisories](https://github.com/JulesMellot/hearsmith/security/advisories/new)
rather than public issues.

Areas of particular interest:

- `helper/` — the elevated helper must only accept its whitelisted
  commands.
- `core/src/update.rs`, `app/src/win/updater.rs` — download origin and
  checksum verification.
