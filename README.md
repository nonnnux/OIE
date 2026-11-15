# OIE — Open Intelligence Engine

Phase 2.5 adds a deterministic CPU semantic layer: exact mention spans, catalog
identity candidates, narrowly scoped claims with modality/attribution, source
dependency reviews and temporal/unit-aware correlation candidates. PostgreSQL
preserves every interpretation/review revision; approved records use the existing
crash-safe Neo4j outbox. **Automatic identity promotion stays disabled.** Synthetic
evaluation is not independent human verification. See [actual Phase 2.5 results](docs/validation/phase25/REPORT.md),
[semantic model/API](docs/SEMANTIC_MODEL.md), [resolution](docs/ENTITY_RESOLUTION.md),
[claim grammar](docs/CLAIM_EXTRACTION.md) and [evaluation protocol](docs/EVALUATION.md).

M3.0-A adds an explicit [typed evaluation v2 contract and pure deterministic scorer](docs/EVALUATION_V2.md).
It preserves legacy evaluation interfaces and uses local synthetic regression fixtures;
independent research validation remains **INCONCLUSIVE**. See the
[implementation and verification report](docs/validation/m30a/REPORT.md).

M3.0-B adds [immutable dataset sealing, leakage controls and PostgreSQL replay](docs/EVALUATION_REPLAY.md).
Its [validation report](docs/validation/m30b/REPORT.md) separates CPU engineering checks
from the PostgreSQL integration gate; an unavailable DB leaves this milestone partial.

```sh
cargo run --locked -- migrate
# Use an actual stored evidence UUID and a catalog reviewed for that source.
cargo run --locked -- semantic-extract --evidence "$EVIDENCE_ID" --config config/semantics.example.json
cargo run --locked -- semantic-review --input review.json
cargo run --locked -- semantic-correlate --left "$LEFT_RUN" --right "$RIGHT_RUN"
cargo run --locked -- semantic-publish --limit 100
curl --fail -H "Authorization: Bearer $OIE_READER_TOKEN" 'http://127.0.0.1:3000/semantic/claims?limit=10'
```

The example catalog's `fixture` identifiers are accepted only for local synthetic
evidence. A run approval file is `{"operation":"run","run_id":"ACTUAL_RUN_ID",
"decision":"approved","basis":"Actual operator review basis","supersedes":null}`.
Approval accepts an interpretation, not a verified fact or resolved identity.
Review CLI uses local DB authorization; no HTTP mutation route was added.

Reproduce CPU-only checks and descriptive evaluation:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
cargo build --example semantic_probe --locked
python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py'
python3 scripts/semantic_evaluate.py crates/oie/tests/fixtures/semantic/heldout.jsonl --output /tmp/oie-semantic-evaluation.json
TEST_DATABASE_URL="$TEST_DATABASE_URL" cargo test --workspace --locked --test pipeline --test reliability --test resilience --test temporal_graph --test semantics -- --ignored --nocapture
```

Integration tests need a dedicated test database; graph/backup tests additionally
need local Neo4j and the documented PostgreSQL tools/container. They preserve new
schemas, databases and UUID namespaces. See the Phase 2.5 report for exact measured
commands, preserved primary/post-hoc results and performance workloads.

Phase 2 adds a temporal evidence graph after the recorded
[Phase 1.75 gate](docs/validation/phase175/REPORT.md). PostgreSQL remains authoritative;
Neo4j is a derived, replayable projection with transactional outbox receipts,
leases, immutable IDs/hashes and isolated rebuilds. Reviewed claim annotations
preserve evidence, ambiguity, contradictions, correction history and independent
time dimensions. No AI or automatic entity/relationship extraction is required.
See [graph schema and operations](docs/GRAPH_SCHEMA.md) and
[actual Phase 2 results](docs/validation/phase2/REPORT.md).

Phase 1.75 adds explicit non-destructive retention simulation, evidence integrity
diagnostics, private logical backups with isolated restore verification, and
reader/admin authorization. See [security](docs/SECURITY.md),
[retention](docs/DATA_RETENTION.md) and [backup/recovery](docs/BACKUP_RECOVERY.md).
Document payloads now require `OIE_READER_TOKEN` or `OIE_ADMIN_TOKEN`; operational
endpoints require admin. Unset tokens fail closed. `/sources` remains public only
for ID/name/category metadata, and raw bodies have no HTTP endpoint.

```sh
cargo run --locked -- migrate
cargo run --locked -- integrity
cargo run --locked -- retention
curl --fail -H "Authorization: Bearer $OIE_READER_TOKEN" 'http://127.0.0.1:3000/documents?limit=10'
curl --fail -H "Authorization: Bearer $OIE_ADMIN_TOKEN" 'http://127.0.0.1:3000/metrics'
```

Supply unpredictable role tokens through your secure service environment; do not
copy or commit a fixed sample credential. Existing authenticated document response
shapes remain compatible. Apply migrations explicitly before using new operations.

Phase 0–1.5: a domain-neutral Rust pipeline for **reviewed, lawfully accessible
public RSS and JSON endpoints**. It preserves response bytes and attribution,
deduplicates normalized content in PostgreSQL, coordinates scheduled workers and
request budgets through PostgreSQL, and exposes GET-only search and metrics.
Collected reports remain reported claims; ingestion never verifies their truth.

Code is MIT licensed; synthetic fixtures are CC0-1.0. Third-party software and
collected sources retain their own licenses and terms.

See [architecture and decisions](docs/ARCHITECTURE.md) for the evidence model,
failure semantics, temporal requirements and Neo4j driver evaluation. Actual
verification results are recorded in [docs/VALIDATION.md](docs/VALIDATION.md).

## Requirements and layout

Rust stable with rustfmt/Clippy, a C build toolchain and CMake for TLS dependencies,
PostgreSQL 17, and Docker Compose v2 (or Podman
with podman-compose). The checked-in Cargo.lock fixes Rust dependency resolution.
Container tags track maintained major/LTS releases; pin reviewed image digests
when deploying. No Python analysis, AI credentials or external accounts are needed.
With Podman, replace `docker compose` below with `podman compose`.

```
crates/oie/src/      config, HTTP/policy, normalization, pipeline, scheduling, storage, API, graph
crates/oie/migrations/  forward-only SQL migrations embedded in the binary
crates/oie/tests/    reproducible fixtures and opt-in PostgreSQL/process integration tests
crates/oie/examples/ benchmark with correctness checks and JSON measurements
config/             local fixture registry and disabled, reviewed public sources
docs/               architecture and actual verification results
```

## Run the local fixture pipeline

These commands use synthetic CC0 fixture data; they do not collect a live website.
The sample passwords are local development values. OIE does not load `.env`
automatically; Compose does. Export the following values in each OIE shell:

```sh
export POSTGRES_PASSWORD=oie_local_development
export NEO4J_PASSWORD=oie_graph_development
export DATABASE_URL=postgres://oie:oie_local_development@127.0.0.1:5432/oie
export RUST_LOG=oie=info
docker compose up -d --wait postgres
cargo run --locked -- validate
cargo run --locked -- migrate
```

Serve fixtures in another terminal (Python's standard-library server only):

```sh
python3 -m http.server 8090 --bind 127.0.0.1 --directory crates/oie/tests/fixtures
```

Then collect, repeat, and start the read API:

```sh
cargo run --locked -- ingest --config config/sources.example.toml
cargo run --locked -- ingest --config config/sources.example.toml
cargo run --locked -- serve --listen 127.0.0.1:3000
```

The first run inserts 2 RSS documents and 1 additional JSON document (the other
JSON item shares RSS content). The second run inserts 0 documents. Each run still
adds fetch/evidence records so observation history is preserved. `--source
fixture-rss` collects only that source. Disabled sources are registered but not
contacted. Failure of one source permits others to run and returns a nonzero exit.

```sh
curl --fail 'http://127.0.0.1:3000/healthz'
curl --fail 'http://127.0.0.1:3000/sources'
curl --fail -H "Authorization: Bearer $OIE_ADMIN_TOKEN" 'http://127.0.0.1:3000/metrics'
curl --fail -H "Authorization: Bearer $OIE_READER_TOKEN" 'http://127.0.0.1:3000/documents?q=catalog&limit=10'
curl --fail -H "Authorization: Bearer $OIE_READER_TOKEN" 'http://127.0.0.1:3000/documents?source=fixture-json&limit=20&offset=0'
curl --fail -H "Authorization: Bearer $OIE_READER_TOKEN" 'http://127.0.0.1:3000/documents/REPLACE_WITH_RETURNED_UUID'
```

`GET /documents` supports `q` (literal case-insensitive substring, ≤256 characters),
`source`, `limit` (1–100, default 20), and `offset` (0–10000, default 0). Empty `q`
lists recent documents. Result/detail provenance includes up to 20 latest evidence
records plus `evidence_count`; the complete history and raw bodies remain in the
database. Missing IDs return 404, invalid bounds 400, DB errors 503. No write API
or raw-body endpoint exists. Responses contain text/markup as JSON strings; any
future UI must render untrusted content safely. `/healthz` checks DB connectivity,
not whether migrations have been applied.

Optional graph server, independent of ingestion:

```sh
docker compose --profile graph up -d --wait neo4j
```

The graph projector uses Neo4j's official Query API through existing reqwest;
the collection worker remains independent. Bindings are local-only. Volumes preserve data;
do not remove volumes containing evidence without an approved retention action.

```sh
# Read-only base provenance graph, reconstructed into a new UUID namespace:
cargo run --locked -- graph-rebuild --label local-evidence
# Use the returned health.namespace for traversal and the continuous projector.
export OIE_GRAPH_NAMESPACE=REPLACE_WITH_RETURNED_UUID
cargo run --locked -- graph-project --namespace "$OIE_GRAPH_NAMESPACE" --once
cargo run --locked -- graph-verify --namespace "$OIE_GRAPH_NAMESPACE"
# Restart serve with this namespace/environment to enable bounded neighborhoods.
curl --fail -H "Authorization: Bearer $OIE_READER_TOKEN" 'http://127.0.0.1:3000/graph/claims?limit=10'
curl --fail -H "Authorization: Bearer $OIE_ADMIN_TOKEN" 'http://127.0.0.1:3000/projection/health'
```

Claim/entity results are initially empty: only explicit, reviewed evidence-anchored
annotations create them. Use `knowledge-import --input reviewed.json` with the
[documented import fields](docs/GRAPH_SCHEMA.md#authority-and-conservative-annotation).
The base graph still contains source revisions, documents, observations and evidence.

## Phase 1.75–2 checks and graph benchmark

All commands use isolated synthetic test schemas/graph namespaces and preserve them.
Use a dedicated PostgreSQL test DB and the local Neo4j credentials, never a production
DB. For container-backed backup tests set `BACKUP_TEST_CONTAINER=oie_postgres_1`
and optionally `BACKUP_CONTAINER_ENGINE=podman` (or `docker`). Without that setting,
matching native PostgreSQL client tools are required.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --locked --test pipeline --test reliability --test resilience --test temporal_graph -- --ignored --nocapture
cargo build --workspace --locked
cargo build --release --example graph_benchmark --locked
# TEST_DATABASE_URL and NEO4J_PASSWORD must be configured for this opt-in runner:
python3 scripts/graph_benchmark.py --output /tmp/oie-graph-measurements --size 500
python3 scripts/graph_benchmark.py --output /tmp/oie-graph-measurements --size 5000
```

The benchmark requires `/usr/bin/time`, Python's standard library, container exec
and cgroup v2; the Rust example can run directly when resource sampling is unavailable.
Files use exclusive creation, so choose a new output directory when repeating a run.
See the [measurement protocol](docs/validation/phase2/BENCHMARK_PROTOCOL.md).

## Register a real source

Copy the TOML example to a new registry file and review the endpoint, terms,
licensing, personal-data content, and permitted request frequency. Set
`policy.public_access = true` only after this review, record `reviewed_at` in UTC,
and describe the usage basis in `license` and `access_review`. This records your review, not a legal conclusion
by OIE. The example entries describe local fixtures and must not be reused as a
review attestation for another site. `min_interval_ms` is the minimum **origin**
request spacing; choose a value at least as restrictive as the source's policy.

RSS uses title, content/description, GUID, link and optional RFC 2822 pubDate.
JSON uses RFC 6901 pointers: `items_pointer` selects an array (`""` for a root
array); title/body pointers select strings on each item. Optional ID supports
string/number; URL and timestamps support strings/null/absence. Dates must be
RFC 3339 by default, or integer Unix milliseconds with `timestamp_format =
"unix_milliseconds"`. Configured required fields or malformed optional values fail the whole
batch. Publication/update times remain nullable source assertions.

```toml
[sources.collector]
kind = "json"
items_pointer = "/results"
title_pointer = "/heading"
body_pointer = "/description"
id_pointer = "/identifier"          # optional
url_pointer = "/link"               # optional
published_at_pointer = "/published" # optional
modified_at_pointer = "/updated"    # optional
```

`[http]` configures total per-request/body timeout, response byte limit, retry count
and backoff/wait budget. Registry validation rejects unknown keys, duplicate IDs,
invalid pointers, URL credentials, common credential query keys and absent reviews.
Only HTTP(S) GETs are supported. No authentication headers, bypasses, recursive
crawling, redirects or API pagination are implemented. Every request revalidates
DNS addresses and pins the HTTP connection to the checked public addresses;
private, loopback and special-use destinations are blocked. Only synthetic local
registries should use `[http] allow_loopback_fixtures = true`.
robots.txt is checked before every collection. Authentication/robots errors fail
closed; robots 404/410 means absent policy. Rate limits include robots and retries;
Retry-After is honored or the run fails rather than retrying early. Rate state is
persistent and shared across workers using the same database/schema. Restrictive updated terms and
licenses still require human review. Do not enable a source with unnecessary
personal data: its full raw response will be preserved.

### Reviewed live-source smoke test (opt-in)

`config/sources.live.toml` contains USGS earthquake GeoJSON, NIST news RSS and
Federal Reserve Board press RSS. All are **disabled** by default. Their first-party
documentation, dated review, field mappings, observed robots behavior and licensing
exceptions are recorded in [docs/SOURCES.md](docs/SOURCES.md). No numeric provider
quota was found; the three-second origin gap is an operator limit, not an invented
permission or redistribution license. Review current terms before enabling collection.

Use a dedicated live DB, migrate it, then explicitly run one bounded pass:

```sh
export DATABASE_URL=postgres://oie:oie_local_development@127.0.0.1:5432/oie_live
docker compose exec postgres createdb -U oie oie_live
cargo run --locked -- migrate
cargo run --locked -- validate --config config/sources.live.toml
cargo run --locked -- live-smoke --config config/sources.live.toml --allow-live
```

`live-smoke` temporarily enables these entries for one pass and persists their
reviewed config as run snapshots. It does not arm a recurring schedule. It is
excluded from ordinary tests and CI. Source payloads are preserved in the chosen
DB; repository validation artifacts contain counts/hashes, not copied live bodies.

### Scheduled collection

Copy a reviewed registry, explicitly enable the desired entries, and configure:

```toml
[sources.schedule]
interval_secs = 3600
freshness_secs = 10800
lease_secs = 60
run_timeout_secs = 300
max_attempts = 3
retry_base_secs = 30
```

```sh
cargo run --locked -- worker --config config/sources.enabled.toml --poll-ms 1000
```

Only `worker` arms recurring jobs for enabled entries with a schedule. `validate`,
`migrate`, `serve` and one-shot `ingest` do not arm them. A worker registers its
registry on startup; use the same reviewed registry for cooperating workers.
Changing a file requires worker restart; set `enabled = false` and register the
updated config to disable a source. This revokes its current lease and disarms
its schedule; a later one-shot re-enable cannot resurrect the old owner or arm
jobs. Restart a worker explicitly to resume recurring collection. Removing a source from a file does not delete
its persisted job or history. To disarm it, explicitly register it as disabled.

Schedules, leases, next due times and retry state use PostgreSQL UTC time.
`FOR UPDATE SKIP LOCKED` prevents duplicate claims; heartbeats renew live leases,
expired owners cannot publish, and workers recover abandoned runs as failures.
Each process runs one job at a time; multiple processes share source leases and
origin budgets. SIGINT/SIGTERM requests cancellation and failure auditing; SIGKILL
leaves a lease/request intent that expires conservatively. Retries use bounded
exponential backoff with jitter; after the configured job-attempt limit, collection
resumes at the regular interval. See [architecture](docs/ARCHITECTURE.md) for timing
and failure semantics.

`GET /metrics` reports actual attempts/results, failure categories, retries,
latencies, document/evidence counts, freshness and registered-source coverage.
Fractions include numerators/denominators; an empty denominator gives `null`.
Freshness measures successful collection, not whether the publisher issued new
content. No estimate of all public internet information is made. Raw bodies are
not exposed. `serve` rejects non-loopback binds; production authentication remains
outside this phase.

## Build and verify

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
```

The PostgreSQL test is explicitly ignored in the ordinary suite so DB-free tests
remain runnable. It is not counted as a pass until separately executed. Create a
dedicated test DB once, then run:

```sh
docker compose exec postgres createdb -U oie oie_test
export TEST_DATABASE_URL=postgres://oie:oie_local_development@127.0.0.1:5432/oie_test
cargo test --workspace --locked --test pipeline -- --ignored --nocapture
cargo test --workspace --locked --test reliability -- --ignored --nocapture
cargo test --workspace --locked --test resilience -- --ignored --nocapture
```

The test requires PostgreSQL schema-creation privileges. Each execution uses a
unique `oie_test_<uuid>` schema, never truncates or drops existing data, and prints
the schema name for inspection. Repeated tests leave schemas; use an ephemeral
test database or remove only reviewed test artifacts yourself. Tests cover both
formats, repeated and concurrent ingestion, raw preservation, attribution,
source revisions, parser and transaction failure isolation, HTTP retries,
timeouts, byte limits, robots denials and read-only API behavior. Reliability tests
also exercise two real worker processes, SIGKILL/restart, expired lease fencing,
database outages, interrupted transactions, shared cooldowns, migration preservation
and metrics. No public network source is needed. CI runs all three suites against
an ephemeral PostgreSQL service. Tests leave their unique schemas and controlled
process logs intact; they do not stop unrelated services.

For repeatable local performance measurements, use a dedicated benchmark DB:

```sh
export BENCH_DATABASE_URL=postgres://oie:oie_local_development@127.0.0.1:5432/oie_bench
docker compose exec postgres createdb -U oie oie_bench
cargo build --release --locked --example benchmark
/usr/bin/time -v ./target/release/examples/benchmark > benchmark.json 2> benchmark-resources.txt
```

The benchmark creates a unique schema, serves synthetic local JSON, checks
deduplication/recovery invariants, and measures normalization, end-to-end ingestion,
transaction writes, duplicate observation cost and idle scheduler ticks. CPU/peak
RSS from `time` cover the application and fixture server; PostgreSQL is separate.
See [Phase 1.5 results](docs/validation/phase15/REPORT.md) for workload and actual values.

Structured JSON logs go to stderr, command result JSON to stdout. Query terms,
response bodies and credentials are excluded. Audit failed/stale runs directly:

```sql
SELECT id, source_id, state, error_code, started_at, finished_at
FROM ingestion_runs ORDER BY started_at DESC;
```

Known limits: basic substring search, at most 20 provenance entries in API views,
single-response collectors, growing raw/evidence storage, and no production
authorization, retention, backup or encryption setup. Coordination requires all
workers to share one database/schema and a working clock. An unavailable DB fails
closed; newly received bytes may remain unavailable after a crash/outage. Retention
must be reviewed before sustained collection; no automatic deletion is implemented.
