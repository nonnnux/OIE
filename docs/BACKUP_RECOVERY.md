# PostgreSQL backup and isolated recovery

OIE uses standard PostgreSQL **custom-format `pg_dump` archives**, not a custom
data format. A separate JSON manifest describes the snapshot, versions, counts,
fingerprints and SHA-256. See the official [pg_dump](https://www.postgresql.org/docs/17/app-pgdump.html),
[pg_restore](https://www.postgresql.org/docs/17/app-pgrestore.html) and
[snapshot synchronization](https://www.postgresql.org/docs/17/functions-admin.html#FUNCTIONS-SNAPSHOT-SYNCHRONIZATION-TABLE)
documentation. This is a logical single-database workflow, not cluster roles,
continuous WAL/PITR, an encrypted archive or a production recovery guarantee.

## Backup

Use a dedicated OIE database's public schema and a whole-database `DATABASE_URL`
without search_path `options`. The CLI verifies that its database and external
tools target the same PostgreSQL instance using `pg_control_system()`, then
requires matching pg_dump/pg_restore/server major versions. It accepts only known
successful migration checksums; an older known schema can be backed up before
upgrade. Unknown/failed/modified migrations or inconsistent evidence are rejected.

```sh
cargo run --locked -- backup --directory /tmp/oie-private-backup-UNIQUE \
  --pg-container oie_postgres_1 --container-engine podman
```

Without `--pg-container`, matching local PostgreSQL tools must be on PATH. Container
mode uses the existing container's local socket and verifies its instance identity;
it does not launch a service or modify container settings. Client passwords use
environment variables, never command arguments/output. PostgreSQL ownership/backup
authorization and access to `pg_control_system()` are prerequisites.

The destination directory must be new under an existing parent (0700); artifacts
are created exclusively (0600). No existing artifact is overwritten or deleted.
`.oie/` and `*.dump` are Git-ignored, but operators must still avoid committing
private manifests/diagnostics from other paths. Partial failed archives remain
for review and have no successful manifest.

The operation exports a repeatable-read, read-only snapshot, computes ordered
per-row SHA-256 fingerprints of OIE evidence and installed operational tables,
and passes that same snapshot to `pg_dump` while keeping its transaction alive.
Fingerprint serialization fixes UTC and hexadecimal bytea representation. The
manifest includes counts and a digest of sorted row digests; actual bytes are
inside the private archive. `pg_restore --list` verifies readability and a complete
archive hash/size is recorded. Fingerprints are evaluated for the known OIE tables;
extra application tables added outside OIE's schema contract are not individually
fingerprinted. Large tables cost a full scan; no throughput guarantee is made.

## Isolated restore

```sh
cargo run --locked -- restore --directory /tmp/oie-private-backup-UNIQUE \
  --target-database oie_restore_UNIQUE_LOWERCASE \
  --pg-container oie_postgres_1 --container-engine podman
```

Choose a new lowercase `oie_restore_*` name. The command validates hash/size and
version compatibility, rejects the source DB, and creates a new database. Existing
names fail. There is no `--clean`, database overwrite, drop or destructive migration.
The restore uses `--exit-on-error --no-owner --no-acl`; original login roles and
ownership are deliberately not recreated. Restore only trusted OIE archives:
PostgreSQL dumps can contain executable schema definitions authored by the source
administrator; a manifest hash is integrity checking, not a signature.

It compares every manifest table count/fingerprint **before** migration, then
applies forward-only migrations in the isolated DB. All historical evidence table
fingerprints must still match afterward. Required reference/hash/timestamp and
migration diagnostics must pass, followed by application document/provenance reads.
A private restore log/report and an audit event record the result. If a step fails,
the partial isolated DB remains for investigation; it is never silently repaired
or cleaned. Original data remains untouched.

## Recovery point and duration

The recoverable point is the exported snapshot. `snapshot_at` records server UTC
immediately after export; transactions committed later are not included. It is
not a WAL position or a zero-loss claim. Tests continuously insert synthetic audit
records during backup, then restore exact snapshot fingerprints and confirm that
a post-backup marker is absent. The operator's backup frequency and failures
determine possible recovery-point loss; no production RPO is guaranteed.

The reported RTO measures from isolated database creation through archive restore,
fingerprint validation, forward migrations, integrity checks and application reads.
It excludes incident discovery, provisioning a new host, archive transport and
final report writing. Backup's recorded duration ends near manifest creation;
it is not an end-to-end disaster recovery estimate. Times from the actual bounded
local experiment are in [Phase 1.75 report](validation/phase175/REPORT.md).

Phase 2 backups also fingerprint knowledge annotations, outbox snapshots, graph
identity, projection targets/receipts and expected object manifests when present.
Restoring them does not authorize writes into the original Neo4j namespace: owner
checks bind targets to the database name/schema and graph identity. Create a fresh
target and run `graph-rebuild`; retain the older graph until the new fingerprint
is verified. Neo4j itself is derived, so its binary store is not the evidence backup.

Before sustained operations, define backup frequency, encryption/key handling,
off-host copies, restricted operator roles, retention/legal holds for archives,
failure notifications and repeated restore drills. Native Docker, alternate major
versions, cross-host recovery, power loss and WAL/PITR require separate validation.
