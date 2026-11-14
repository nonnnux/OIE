# Validation record

## Phase 1.75 + Phase 2 — 2026-10-29

The [Phase 1.75 report](validation/phase175/REPORT.md) and
[gate](validation/phase175/gate.json) were recorded before Phase 2. Actual logical
backup and isolated restore of existing real-source evidence succeeded: 251
documents and 261 item evidence records preserved, exact snapshot fingerprints
matched, measured local recovery duration **0.637 s**. Retention remains dry-run;
reader/admin boundaries, raw denial, audit and integrity diagnostics passed.
Its report/gate and historical validation artifacts remain unchanged.

The [Phase 2 report](validation/phase2/REPORT.md) contains final implementation,
failures, commands, graph reconstruction, HTTP checks and measurements. Final
formatting, strict Clippy and locked build passed. **25 ordinary + 21 DB/process/
graph integration tests = 46 distinct passed**, zero final failures. The first
ordinary test attempt hit sandbox socket `EPERM`; the identical command passed
in the permitted runner, and both logs are preserved. Real loopback API smoke
passed 17 checks. Hosted GitHub CI was configured but not executed.

The real-evidence graph was rebuilt twice from the isolated restore: **524 nodes,
792 relationships**, identical stable IDs and payload fingerprints. Original DB
fingerprints (nine tables), restored historical evidence (eight tables) and
92 protected historical files were verified unchanged. Only isolated restoration/
test environments received migrations 0004/0005; no public source was recollected.

Final release synthetic runs used **500 and 5,000** documents and a frozen amended
protocol. The larger run projected **29,768 nodes / 64,016 relationships** in
**22.916 s** (1,299 nodes/s, 2,793 relationships/s); its second reconstruction
took **24.458 s** with identical fingerprint and duplicate-free replay. Temporal
claim/evidence/three-hop p95 samples were **6.435 / 0.519 / 9.862 ms**, each over
100 sequential samples. **All hub traversals were bounded/truncated**; these are
not exhaustive traversal times, concurrent-load SLAs or real-world ingestion rates.
Storage, CPU, measured client peak RSS and sampled server memory are fully reported.

Current operational/security semantics are in [GRAPH_SCHEMA.md](GRAPH_SCHEMA.md),
[SECURITY.md](SECURITY.md), [DATA_RETENTION.md](DATA_RETENTION.md) and
[BACKUP_RECOVERY.md](BACKUP_RECOVERY.md). Earlier sections below are historical.

## Phase 1.5 — 2026-10-28

See the [complete Phase 1.5 engineering report](validation/phase15/REPORT.md) for
commands, public-source reviews, database migration checks, fault injection,
performance measurements and limitations. Final results: formatting, Clippy and
build passed; **21 ordinary tests + 12 PostgreSQL/process tests passed**, including
all existing Phase 0/1 tests. USGS, NIST and Federal Reserve Board live collection
succeeded; the final dedicated DB contains **251 canonical content documents,
261 item evidence records and six HTTP archives**. No public schedules were armed.

The release synthetic benchmark measured median end-to-end **3,662 documents/s**
over three 500-item batches; this is not external-feed or production throughput.
The process termination/restart test recovered in **6.084 seconds** with a one-second
test lease and conservative outstanding-request expiry. Detailed outputs and
denominators are linked in the report. No failing available checks remain.

## Phase 0 + Phase 1 verification (historical)

The following record describes the earlier Phase 0/1 snapshot. Its exclusions
(scheduler, live sources, shared rate limits) have since been addressed above;
its original fixture artifacts remain unchanged.

Executed locally on 2026-10-28. All source payloads were synthetic fixtures; no
live public intelligence source was ingested. This report distinguishes the
working pipeline from unimplemented later phases.

## Environment

* Rust / Cargo **1.99.1 stable**, edition 2024; checked-in Cargo.lock.
* Podman **5.8.7**, podman-compose **1.6.0**. The Docker executable was absent;
  the provided Docker Compose file was executed through Podman Compose.
* Final DB integration suite: Compose PostgreSQL **17.11**. An earlier suite also
  passed against an isolated PostgreSQL 17.6 before the final refinements.
* Optional graph service: Neo4j **5.26.32**, including a successful authenticated
  `cypher-shell RETURN 1` container healthcheck. This checks the server, not a Rust
  graph driver's compatibility.
* Resolved image identities for this run:
  * PostgreSQL: `sha256:0b81cec82228160abfa753aeaad0609b709eb26eeb950f2e404ad2326e1cc370`
  * Neo4j: `sha256:ecc8dd9c875bb77aa57ac50bdcd4145720eb0f118255d00b04122b7f2db692ca`

No global Rust installation or system settings were changed. Rust was installed
under `/tmp/oie-tools` for this verification. In this current environment, these
shell exports make the documented Cargo commands available:

```sh
export CARGO_HOME=/tmp/oie-tools/cargo
export RUSTUP_HOME=/tmp/oie-tools/rustup
export PATH=/tmp/oie-tools/cargo/bin:$PATH
```

This temporary toolchain can disappear when `/tmp` is cleaned; a normal development
installation of stable Rust satisfies the repository's toolchain requirements.

## Final automated results

The commands below were executed with the temporary toolchain. Cargo build/test/
Clippy runs also used `--offline` after fetching and locking dependencies.

| Command | Actual result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS, no warnings |
| `cargo build --workspace --locked` | PASS |
| `cargo test --workspace --locked` | **14 passed**, 0 failed; 3 DB tests explicitly ignored in this invocation |
| `TEST_DATABASE_URL=... cargo test --workspace --locked --test pipeline -- --ignored --nocapture` | **3 passed**, 0 failed |
| `podman compose --profile graph config` | PASS |
| `podman compose --profile graph up -d` | PASS after fully qualifying image names |
| PostgreSQL and Neo4j container healthchecks | PASS, both healthy |

**17 distinct automated tests passed**: 10 library tests, 4 DB-free CLI/HTTP tests,
and 3 separately executed PostgreSQL integration tests. Ignored tests were not
counted as successes before the explicit integration invocation. Raw final outputs:
[ordinary suite](validation/tests.txt), [PostgreSQL suite](validation/postgres-tests.txt).

Coverage includes configuration/policy validation, credential URL rejection,
config error redaction, configurable root JSON arrays, optional timestamps,
numeric IDs, Unicode/whitespace normalization, hash framing, RSS/JSON equivalence,
malformed batches, origin pacing and cooldown, retry classification, redirects,
encoded/oversized entity bytes, response-body timeout, raw persistence, cookie
exclusion, concurrent deduplication, source snapshots and revisions, atomic
transaction rollback, robots restrictions, retry exhaustion/Retry-After budgets,
API pagination/filtering, literal wildcard handling, SQL-injection-shaped input,
invalid/NUL queries, read-only routing and database-unavailable responses.

Each DB test creates a unique schema and leaves it intact. The final suite's three
schema names are in the PostgreSQL output file. Earlier test schemas and evidence
were also preserved; no existing records were truncated, deleted, or dropped.

## Actual CLI and HTTP checks

The local fixture server on `127.0.0.1:8090` was used with the unchanged example
registry. Migrations were applied to Compose's `oie` database. Results:

| Step | RSS inserted / duplicates | JSON inserted / duplicates | Total documents |
|---|---|---|---|
| First collection | 2 / 0 | 1 / 1 | **3** |
| Identical collection again | 0 / 2 | 0 / 2 | **3** |
| Intentional RSS 404 | failure, existing documents retained | 0 / 2, still executed | **3** |
| Select only JSON, restore normal registry | not contacted | 0 / 2 | **3** |

Evidence: [first ingest](validation/cli-first.jsonl),
[repeat ingest](validation/cli-repeat.jsonl),
[failure probe](validation/cli-failure.jsonl),
[selected source](validation/cli-selected-source.jsonl).
The mixed failure invocation exited **1**, while JSON collection still completed.
Its four structured events include source IDs, run IDs, timestamps and error/status
information; bodies and credentials were not logged. The final CLI fatal summary
is a human-readable stderr line. The earlier normal ingests inherited an environment
filter suppressing info events, so their captured stderr files are empty; the failure
and selected-source probes explicitly used `RUST_LOG=oie=info`.

A real Axum server on `127.0.0.1:3000` was queried over HTTP using Python's standard
library, in addition to automated router tests. Health and source listing worked;
case-insensitive `CATALOG` search returned one document with both source attributions;
detail/filter/pagination queries worked; literal `%` did not match all documents;
invalid/NUL queries returned **400**; POST returned **405**.
The snapshot captured after the repeat collection contained four evidence records
for the shared catalog document. See [HTTP check summary](validation/live-api.json)
and [search response snapshot](validation/live-search.json). Later CLI probes added
observations without adding documents.

After all CLI probes, the development DB has 3 documents, 12 evidence records,
14 preserved HTTP responses, and 7 runs (6 succeeded, 1 intentionally failed,
0 running). See [counts](validation/cli-database-counts.json). This deliberate
failure remains in history; the current source registry was restored to the
normal example. [Compose service state](validation/compose-services.txt) was
captured while both services were healthy.

## Failures encountered and resolved

* No Rust or Docker executable was initially available. Used an isolated temporary
  Rust toolchain and the existing Podman/Compose installation.
* Restricted execution denied socket creation (`Operation not permitted`) and
  Podman's runtime paths. Re-ran local HTTP/DB checks through permitted execution;
  tests were not weakened or marked successful in the restricted run.
* SQLx 0.9 rejected dynamically formatted query strings via `SqlSafeStr`. Replaced
  production query assembly with QueryBuilder and bound parameters; test schema
  setup uses a generated UUID identifier and a bound search-path setting.
* The first raw TCP timeout fixture wrote a response on accept without waiting
  for request bytes. Added that handshake, then verified that response headers and a
  partial body are received before the request-wide timeout fires.
* Clippy caught a collapsible branch and an unchecked read amount in that fixture;
  both were fixed without suppressing warnings.
* Podman could not resolve short container image names without an interactive
  prompt. Qualified both images with `docker.io/library/`; Compose then started
  both databases successfully without changing registry/system settings.
* `graphify update .` completed using local code extraction. Its optional SQL
  parser is absent, so the migration is omitted from that auxiliary graph. SQL
  correctness was tested against PostgreSQL directly. No extra parser dependency
  or semantic/AI graph extraction was installed.

## Decisions and remaining limits

The [architecture](ARCHITECTURE.md) records the decisions: one Rust application,
PostgreSQL as the evidence system of record, content-level deduplication with
per-observation provenance, atomic publication of validated batches, explicit
observation/report/verification/inference distinctions, and a graph contract
without speculative extraction or a mandatory Neo4j dependency.

Not verified: live public source compatibility/permissions, native Docker engine
behavior, Rust Neo4j driver integration, GitHub-hosted CI execution, production
authorization/retention/backup policy, high load, or cross-process rate coordination.
The pipeline has no scheduler, API pagination collector, entity extractor, AI agent,
or forecasting component. These remain outside Phase 0/1.

The API is local and unauthenticated. Raw evidence can contain any data returned by
an enabled source; operators must review collection scope and lawful usage first.
Source review text is an attestation, not automated legal verification. Rate state
and server cooldown are in-process; callers must honor cooldowns across restarts
and coordinate repeated invocations. API provenance views are capped at 20, and
raw/history storage grows with observations. DB history is append-only through
OIE, not tamper-proof against a database owner.

The Compose databases, synthetic fixture server and read API are left running on
loopback for inspection. The extra PostgreSQL 17.6 test container was stopped and
retained with its test data. No services were exposed on a public interface.
