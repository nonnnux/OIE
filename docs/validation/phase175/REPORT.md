# Phase 1.75 validation — PASS

Date: **2026-10-29 (Asia/Seoul)**; instrument timestamps below are UTC. This report
was written **before Phase 2 implementation**. All mandatory Phase 1.75 gates
passed. Prior Phase 1.5 counts/performance are historical results; only results
explicitly executed here are reported as new validation.

## Quality gate

| Criterion | Actual result / evidence |
|---|---|
| Consistent logical backup | PASS; [manifest](live-backup.json), pg_dump custom archive, exported read-only snapshot |
| Isolated restoration | PASS; [restore report](live-restore.json), fresh `oie_restore_phase175_live_20261029_a` |
| Restored records/provenance | Exact table fingerprints before migration; required references/hashes and application reads passed; [integrity](live-integrity.json) |
| Original/historical data | Original DB fingerprints unchanged; 83 prior artifacts/migrations/manifests checked unchanged; [preservation](preservation.json) |
| Explicit retention/holds | PASS; [actual dry-run](live-retention.json), deterministic expiry/hold/shared-content regression |
| Destructive retention disabled | PASS; no executor/delete command, no automatic repair or hold-release command |
| Access control | PASS; actual HTTP anonymous material 401, reader material 200, reader metrics 403, admin metrics 200; [checks](live-api.json) |
| Raw material protected | No raw HTTP endpoint for any role; private archive directory 0700 / files 0600; actual SQL reader denied raw bytes/update |
| Existing/new tests | **40 distinct passed**: 23 ordinary + 17 database/process/restore tests, 0 failed |
| Formatting/static/build | All PASS; [fmt](fmt.txt), [Clippy](clippy.txt), [build](build.txt) |

No Phase 2 code, Neo4j write or graph schema migration was implemented before
this gate. Existing GraphStore contract/provisioned server remain unchanged here.

## Actual backup and recovery experiment

Original DB: `oie_phase15_validated_live`, containing migrations **1–3**, three
sources/revisions/runs, six preserved fetches, **251 content documents and 261
evidence records**. No source was recollected. The original database was neither
migrated nor modified by the experiment.

The snapshot was exported at approximately **2026-10-29T09:33:33.609271Z**. The
private standard archive is **120,445 bytes**, with its exact SHA-256 in the
manifest. Recorded backup operation duration: **0.714897 seconds**. Private files
remain under `/tmp/oie-phase175-live-backup-20261029-a`; raw archives are not in
repository artifacts. `/tmp` is not a durable backup location.

The command created a new isolated DB, restored the archive, compared all nine
original manifest table counts/fingerprints, then applied only migration **0004**
to the isolated copy. All eight evidence/state table fingerprints remained equal
after migration. Application document and provenance reads succeeded; a real
authenticated HTTP server then exercised that restored copy and was terminated
after verification. Measured RTO: **0.637311 seconds**, from isolated DB creation
through restore, verification, migrations and application reads. The source's
`schema_current=false` is expected: it deliberately stays at v3, while its
integrity is valid and the restored copy is current at v4.

Recovery point is the exported consistent snapshot, not later transactions. A
separate reproducible synthetic test continuously wrote audit records during
backup, restored exact snapshot fingerprints and confirmed a later marker was
absent. This demonstrates a consistent bounded recovery point; it does not
promise a zero-loss RPO, production RTO, host recovery or continuous WAL/PITR.
Snapshot time is recorded immediately after export, not a WAL position. Logs and
fingerprint methodology: [backup/recovery](../../BACKUP_RECOVERY.md).

Actual commands (matching tools ran inside the existing PostgreSQL container):

```sh
DATABASE_URL=.../oie_phase15_validated_live oie backup \
  --directory /tmp/oie-phase175-live-backup-20261029-a --pg-container oie_postgres_1
DATABASE_URL=.../oie_phase15_validated_live oie restore \
  --directory /tmp/oie-phase175-live-backup-20261029-a \
  --target-database oie_restore_phase175_live_20261029_a --pg-container oie_postgres_1
```

## Implementation

One Rust crate, no new dependency/service or production credential change.
Forward-only **0004_resilience.sql** adds retention rules, source rights/class
metadata, source/global holds and sensitive-operation auditing. `resilience.rs`
implements checks, simulation and explicitly authorized policy/hold metadata
changes. `backup.rs` implements standard-tool orchestration, major/instance
verification, private exclusive artifacts, shared snapshot fingerprints and fresh
DB restoration. `access.rs` and `api.rs` enforce public/reader/admin boundaries.
CLI exposes integrity, retention, preservation, backup and isolated restore.

Configuration preserves raw vs derived policy distinctions and separately records
technical availability vs redistribution permission. A preserve policy or any
applicable hold protects shared content; future redaction needs a reviewed
tombstone/dependency plan. Nothing deletes data. Operational stderr/journal and
backup archive lifecycle remain operator-managed, rather than being silently
claimed covered by audit-table retention.

`docs/sql/roles.sql` is a reviewed template; deployed login roles were not
modified. A new NOLOGIN role in a rolled-back test transaction exercised actual
column-level metadata access, denied raw-body SELECT and denied evidence UPDATE.
The Compose owner remains a development administrative account. Authentication
is a single reader/admin trust domain, not per-user/tenant identity management.

## Automated checks and failures

Executed with Rust/Cargo **1.99.1**, PostgreSQL **17.11**, existing Podman Compose
services. Authorized execution was needed for sockets/container access; no system
installation or settings were changed. Cargo also used `--locked --offline`.

* `cargo fmt --all -- --check`: PASS.
* `cargo clippy --workspace --all-targets -- -D warnings`: PASS.
* `cargo test --workspace --locked`: **23 passed**, 17 DB tests explicitly ignored;
  [ordinary log](tests.txt).
* `TEST_DATABASE_URL=... cargo test --workspace --locked --test pipeline --test reliability --test resilience -- --ignored --nocapture`:
  **17 passed** (3 existing pipeline, 9 existing reliability, 5 resilience);
  [integration log](postgres-tests.txt).
* `cargo build --workspace --locked`: PASS.

New tests cover private archive integrity/tampering, refusal to overwrite an
existing restore DB, concurrent-write snapshot consistency, source/global holds,
shared-document preservation, rights/availability separation, API/SQL privilege
denials, audit persistence and diagnostics that detect injected hash/revision/
migration corruption without repairing it. Corruption is confined to newly created
synthetic schemas, retained for inspection. Existing ingestion, crash recovery,
deduplication and source-policy regressions still pass.

Initial Clippy found a redundant Result wrapper and unused shared fixture helpers.
The wrapper was simplified; the new tests now exercise those helpers through
meaningful source-request/audit checks. No lint suppression was added. Final
available tests and checks have no remaining failure. Old document tests were
updated to present a generated authorized test token; response shapes and behavior
are preserved behind the newly required authorization boundary.

## Limits and handoff to Phase 2

No destructive retention/repair, production identity platform, remote bind,
encryption/WORM, archive signing, PostgreSQL server restart/power-loss drill,
cross-host restore, WAL/PITR or hosted CI execution was claimed. A checksum protects
against corruption, not an attacker who can rewrite both manifest and archive.
DB/OS administrators remain trusted. Backup validates known OIE tables and scans
their rows; extra non-OIE tables lack per-table fingerprints. Raw/private material
must not enter public graph or API surfaces. Roles and archive lifecycle require
deployment-specific review before sustained production use.

**Gate outcome: PASS.** Phase 2 may now proceed using the isolated restored copy
as a working authoritative evidence database while the original stays untouched.
