# OIE Phase 1.5 engineering report

Executed locally on **2026-10-28 UTC**. Phase 0/1 was extended in place. No new
Rust dependency, service, AI system, entity extractor or graph adapter was added.
All available final formatting, lint, build and automated checks passed. Bounded
live ingestion succeeded. These results establish the tested foundation, not
production readiness or continuous uptime.

## Implementation and files

| Area | Changed/new files and behavior |
|---|---|
| Scheduling / coordination | `src/scheduler.rs`, `src/coordination.rs`, `src/pipeline.rs`, `src/storage.rs`: PG leases, due claims, heartbeats, fencing, expiry recovery, explicit activation, bounded retries/shutdown |
| Persistent budgets | Same coordination/storage boundary: one active request per origin, crash-safe intent, spacing/cooldowns including robots/retries, bounded waiting, fail-closed DB behavior |
| Network policy | `src/policy.rs`, `src/collector.rs`: per-attempt DNS validation and address pinning, private/metadata rejection, no redirects/proxies, bounded response bodies, observable transport errors |
| Registry / normalization | `src/config.rs`, `src/normalize.rs`, `config/sources.live.toml`: categories, schedules, dated reviews, optional Unix milliseconds, safe distinct parsing failures; v1 content hash unchanged |
| Metrics / CLI / API | `queries/metrics.sql`, `src/api.rs`, `src/main.rs`, `src/lib.rs`, `src/model.rs`: `/metrics`, `worker`, explicit `live-smoke`, loopback-only serving, reservation/peer metadata |
| Tests / benchmark | `tests/reliability.rs`, shared `tests/common/mod.rs`, `tests/pipeline.rs`, `tests/fixtures/geojson.json`, `examples/benchmark.rs`, CI integration invocation |
| Documentation | README, AGENTS, ARCHITECTURE, VALIDATION, SOURCES and this report; fixture registry explicitly opts into loopback networking |

Rust paths above are under `crates/oie/`. Interfaces remain replaceable within one
Rust application. Raw bytes, source snapshots, observations, reported claims and
explicit graph relationship contracts remain distinct. No inferred entity link or
verified fact is produced. Operational details and tradeoffs are in
[ARCHITECTURE](../../ARCHITECTURE.md).

## Schema and historical preservation

* `0001_initial.sql` is unchanged.
* `0002_coordination.sql`: immutable `source_revisions` with config hashes;
  run revision/trigger; fetch reservation and connected-peer fields;
  `source_state` with due time, lease and retry state; `origin_budgets` with
  spacing, active reservation, cooldown and explicit blocked state.
* `0003_explicit_schedule_activation.sql`: default-false `scheduled` field.
  Only an explicit worker invocation arms new recurring jobs.

Upgrade tests start from the actual embedded v1 migration with v1-shaped source
snapshots, real local HTTP bytes and document/evidence rows. The new migration
preserves bytes, snapshots and document UUIDs, backfills revision references, and
re-ingests without new documents. Re-running migrations is tested. Legacy missing
configuration fields keep compatible defaults. Coordination state and new source
metadata are additive; old observations are not rewritten.

[Preservation check](preservation.json): all 49 baseline files remain, all 18
prior validation artifacts are byte-identical, and the initial migration's SHA-256
is unchanged. The pre-change archive remains `/tmp/oie-phase1-baseline-20261028.tar`.
Unique test schemas are retained, never dropped/truncated. No existing service,
database, volume or evidence was removed. Temporary archives/toolchains are not
durable backups. The [source hash manifest](source-sha256.json) records the 35
source/config/lock/build files used for the final checks.

## Actual checks

Rust/Cargo **1.99.1 stable**, PostgreSQL **17.11**, Podman **5.8.7** and Compose
**1.6.0**; the same local Compose databases as Phase 1 were reused. The restricted
runner disallows sockets/Podman runtime access, so authorized execution was used
for network/DB/process checks. Dependencies were already locked and fetched;
Cargo commands also used `--offline`. Temporary Rust path setup remains documented
in [VALIDATION](../../VALIDATION.md).

| Executed command | Result / evidence |
|---|---|
| `cargo fmt --all -- --check` | PASS, [empty success log](fmt-verified.txt) |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS, [log](clippy-verified.txt) |
| `cargo test --workspace --locked` | **21 passed**, 0 failed, 12 DB tests explicitly ignored in this invocation; [log](tests-verified.txt) |
| `TEST_DATABASE_URL=... cargo test --workspace --locked --test pipeline --test reliability -- --ignored --nocapture` | **12 passed**: 3 existing + 9 new; [log](postgres-verified.txt) |
| `cargo build --workspace --locked` | PASS, [log](build-verified.txt) |
| `cargo build --release --locked --example benchmark` | PASS, [log](benchmark-verified-build.txt) |
| `/usr/bin/time -v ./target/release/examples/benchmark` with dedicated `BENCH_DATABASE_URL` | PASS, all workload/dedup/recovery invariants; [JSON](benchmark-verified.json), [resources](benchmark-verified-resources.txt) |
| `oie migrate` then `oie live-smoke --allow-live --config config/sources.live.toml` | PASS, exit 0; [stdout](live-final.jsonl), [structured stderr](live-final-stderr.txt), [exit](live-final-exit.txt) |
| Actual Axum HTTP on `127.0.0.1:3001` | Search/detail/source filter/metrics/health 200; invalid limit 400, POST 405, no raw endpoint 404; [checks](live-api.json) |
| `graphify update .` | PASS, 393 nodes / 888 edges; [log](graphify-verified.txt). The optional SQL parser is missing; SQL was tested directly in PostgreSQL. |

**33 distinct automated tests passed.** Ignored tests are counted only after the
explicit integration execution. No public network is used by these test suites.
CI now includes the new reliability suite, but GitHub-hosted execution itself
was not run from this checkout.

Fault/concurrency checks cover DNS errors/rebinding, refused connections,
truncated bodies, HTTP 429/5xx and Retry-After, body/total timeouts, invalid XML,
malformed JSON, required-field absence and schema drift, closed/unavailable client
pools, transaction backend termination, expired-owner fencing, duplicate source
claims, concurrent origin reservations, cooldown across new clients, unknown
request reservations, two actual worker child processes, SIGKILL/restart, graceful
cancellation, bounded persisted retry cycles, disabled sources, migration
preservation and exact metrics denominators. Existing ingestion/dedup/API tests
remain passing. DB outage injection closes the application's pool and terminates
its own transaction backend; it does not stop the shared PostgreSQL server.

The process crash test killed a worker during content fetch and started a new
process. Recovery took **6.084 seconds** from termination to a successful new run
(one-second test lease, one-second HTTP timeout, five-second reservation safety,
20ms polling). It retained one `lease_expired` failure and one `response_unobserved`
intent, then produced one success and exactly two documents. No old lease could
be renewed or used for publication. This is one controlled local recovery
measurement, not a recovery SLA. Earlier passing runs measured approximately
6.04–6.09 seconds; no confidence interval is inferred.

## Reviewed live sources and results

First-party access, usage, robots, quotas/cadence, licensing exceptions and fields
are documented with official links in [SOURCES](../../SOURCES.md). The checked-in
registry keeps all sources disabled. No numeric client quota was found on reviewed
feed pages; the three-second gap is an operator limit, not an invented permission.
USGS documents minute updates; NIST/Board aggregate feeds have no fixed update SLA
found in the review. All source requests were unauthenticated and no links were crawled.

Final dedicated DB: `oie_phase15_validated_live`. Migrations **1, 2, 3** applied.
UTC window **13:57:13–13:57:27**:

| Source | Format | Items observed | Canonical content inserted | Duplicate content observations |
|---|---|---:|---:|---:|
| USGS day earthquake summary | GeoJSON | 201 | 191 | 10 |
| NIST news | RSS | 40 | 40 | 0 |
| Federal Reserve Board press | RSS | 20 | 20 | 0 |
| Total | | **261** | **251** | **10** |

All three content responses returned **200**; robots were **404 / 200 / 404** in
that order. 404 is absent policy, not explicit permission. Six response archives
total **266,969 bytes**, all complete, with 261 evidence records, three succeeded
runs, zero failures/running runs and **zero armed schedules**. Every document has
source attribution through an observed item/fetch/run/revision. Exact statuses,
timestamps, peer addresses and hashes: [DB metadata](live-database-final.json).
Counts/fractions/freshness: [actual `/metrics`](live-metrics.json). API tests also
verified USGS publication samples are zero, rather than turning event time into
publication time. Repository artifacts omit live bodies and document text.

Identical normalized summaries can describe different source event IDs. The 191
USGS content documents do not mean 191 unique earthquakes: all 201 source item
keys are retained. No entity/event deduplication is claimed. Feed content changed
between smoke passes; identical-payload idempotency is established by deterministic
fixtures, not by assuming a live feed stayed unchanged.

## Performance method and actual measurements

[Benchmark source](../../../crates/oie/examples/benchmark.rs) (repository path:
`crates/oie/examples/benchmark.rs`), [environment](benchmark-environment.json),
[raw verified samples](benchmark-verified.json), [summary](benchmark-verified-summary.json).

AMD Ryzen **7 7435HS**, 8 cores/16 logical CPUs, Linux x86_64; host reports
20,139,164 KiB RAM. Release profile, same-machine TCP to container PostgreSQL 17.11;
`fsync=on`, `synchronous_commit=on`, `full_page_writes=on`, shared buffers 128MB
([DB settings](postgres-benchmark-settings.json)). A shared laptop: no CPU pinning,
frequency lock, cold-cache protocol, power measurement or storage isolation.

Synthetic CC0 JSON has 500 documents per batch and three measured repetitions,
changing a prefix for new batches. Five normalization warmups precede 100 measured
normalizations (50,000 documents). End-to-end stages include persistent lease,
robots, IP policy, local HTTP, normalization and publication. Local fixture origin
gap is **1ms**, so these rates do not describe the live-source three-second gaps.
Commit stages exclude HTTP/normalization but include document/evidence inserts and
run/lease completion. Duplicate stages still insert observation history. Results
are elapsed wall time; no baseline speedup or statistical confidence is claimed.

| Measurement | Actual result |
|---|---|
| Normalization | **175,746 documents/s**, 50,000 documents in 0.284501s |
| End-to-end new content | **3,662 documents/s median**, range 1,680–3,888; 0.136527s median per 500 |
| End-to-end identical repeat | **0.154745s median** per 500 observations, range 0.147625–0.161691s; zero new documents |
| New-content PG commit | **4,679 documents/s median**, range 4,587–5,136; 0.106858s median per 500 |
| Duplicate PG commit | **0.126903s median** per 500 observations, range 0.124400–0.140804s |
| Idle scheduler | 100 empty ticks in 0.054607s, **0.546ms mean/tick** |
| Lease-only recovery probe | **1.069s**, including injected 1.050s sleep; exactly one failed recovery and old renewal rejected |
| Whole application + fixture CPU | **0.55s user + 0.24s system**, 3.42s wall, 23% of one CPU reported by `time` |
| Application peak RSS | **12,788 KiB** (12.49 MiB); not the database's memory |
| Preserved synthetic storage | **3,000 documents, 6,000 evidence records, 1,941,768 raw bytes** |

Duplicate commits were slower than new commits in this workload; conflict lookups
and new evidence still cost work. No optimization was made to hide this result.
Earlier runs around the final Retry-After/disable fixes measured 4,005 and 3,898
documents/s median end-to-end and 111,294/s and 123,843/s normalization;
[first samples](benchmark.json), [second samples](benchmark-final.json) and their
resource logs are retained. There was substantial batch/run variation, including
the final first batch at 1,680 documents/s. No controlled speedup/regression
comparison was performed, and the higher earlier number is not substituted for
the final result.
PostgreSQL is a separate process/container: [before](postgres-verified-resources-before.json)
and [after](postgres-verified-resources-after.json) snapshots show CPU counter increase
about **0.802s**, memory **130.0→135.2 MB**. This snapshot interval includes background
DB activity and is not exclusive benchmark CPU or peak DB memory. Application RSS
must not be presented as total system memory. The actual live pass took about
14.87s including public-network latency and request gaps; its 261 observed items
are a bounded smoke observation, not a sustained throughput estimate.

## Failures found and corrected

* Initial integration runs failed with `lease_lost`: awaiting a heartbeat renewal
  inside a select branch stopped polling collection while its transaction held
  source state. Renewal and collection now run as independently polled futures;
  they are dropped before failure finalization. Existing and new tests then passed.
  [Initial failed log](legacy-integration-initial.txt) is preserved.
* Config registration initially made scheduled sources immediately due even for
  one-shot use. Added default-off explicit activation in migration 0003; regression
  tests verify registration and one-shot completion cannot arm a new schedule.
  Disabling also revokes the active owner and disarms scheduling; a one-shot
  re-enable cannot revive either. The persisted retry/disable regression covers this.
* Final review found valid Retry-After values were only applied to 429/503.
  They now persist pacing on any response, including successful content. A new
  assertion verifies a fresh client makes no early request after a 200 cooldown.
* The initial USGS experiment mapped event origin time into generic publication
  time. Removed that mapping; event time stays in raw evidence and publication
  stays null. The corrected mapper has a regression assertion and final live/API
  verification. Earlier raw bytes and snapshots remain in `oie_phase15_live` and
  [first-pass metadata](live-database-first.json); that experiment's publication
  delay must not be used as publisher delay. Final results use the separate clean
  validation DB; no historical observation was silently rewritten.
* Conservative outstanding-request reservations intentionally delay crash recovery
  beyond source-lease expiry. Tests budget for this actual safety interval rather
  than clearing the origin early to achieve a faster recovery number.
* Routine Clippy issues and validation-script response-envelope/SQL mistakes were
  corrected. Final logs contain no warnings/failures. Public XML bodies unsupported
  by a web research viewer were fetched successfully by OIE itself; that viewer's
  limitation was not reported as an endpoint outage.

## Limits, debt and work before Phase 2

* Source terms, robots and schemas can change. Three bounded live successes do not
  establish continuous operation, world-wide coverage, continuing redistribution
  rights or correctness of claims. Operators must re-review changes and unnecessary
  personal data. Default live configuration remains disabled.
* Coordination requires one shared DB/schema and a sane clock. Arbitrary OS
  suspension cannot physically fence a delayed network send. No egress firewall,
  multi-host chaos/clock-skew test or outage SLA is supplied. Test process death,
  not power loss or PostgreSQL server/volume destruction, was exercised.
* The DB can reject/fail publication safely while newly received bytes remain
  unarchived after an outage. An unobserved intent is explicit; it is not fabricated
  empty content. Production durability needs restricted roles, backups and restore
  drills, encryption and storage controls; DB-owner tampering is not prevented.
* Raw and observation storage grows indefinitely. A reviewed lawful retention
  and deletion workflow is necessary before sustained collection. No automatic
  deletion was introduced. Source config is operator-managed and reloaded on
  worker startup; cooperating workers must agree on config. No live config watcher
  or automatic origin unblock/minimum-gap reduction is implemented.
* Search is substring-based, provenance reads show the latest 20 with total count,
  metrics aggregate full history, collectors read one response without pagination
  or conditional-GET caching. Scale/search/retention changes need measured demand.
* API is unauthenticated and enforced loopback-only. Production authorization and
  public service deployment remain unimplemented. No raw body endpoint exists.
* Neo4j remains provisioned and unused. Driver runtime compatibility, native Docker
  engine behavior, GitHub-hosted CI and sustained production load were not verified
  here. No frontend was changed; API validation used real HTTP rather than UI tests.

Before Phase 2, settle source-specific retention/usage policy, operational roles
and backup recovery, then choose a concrete analysis use case and evidence-backed
evaluation. Do not infer verified facts, entities or confidence from this ingestion
layer. The local API on `127.0.0.1:3001` and validation DBs remain available for
inspection; public-source schedules remain off.
