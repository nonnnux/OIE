# Phase 2 validation — 2026-10-29

**Result: PASS within the documented local, bounded scope.** Phase 1.75 was
completed and its [gate](../phase175/gate.json) / [report](../phase175/REPORT.md)
recorded before Phase 2. The original report SHA-256 remains
`4c945837a8e8e5b9e83d108521af02d76c6af76d81d558734ccb6e29a3c43e93`.
There is no AI agent, LLM extraction, forecasting, domain-specific intelligence
ontology or distributed infrastructure in this implementation.

## What changed

- PostgreSQL retains authority over raw responses, source snapshots, documents,
  evidence and append-only reviewed knowledge annotations. Migration 0005 adds
  the temporal annotation model, durable outbox, projection leases/receipts and
  expected manifests. Migrations 0001–0004 are preserved after application.
- Neo4j 5.26.32 Community is connected through its official Query API using
  existing reqwest. Maintained Rust driver alternatives were evaluated; no Rust
  dependencies or Cargo.lock entries changed. See transport ADR-009 and outbox
  ADR-010 in [GRAPH_SCHEMA.md](../../GRAPH_SCHEMA.md).
- Immutable namespaced graph IDs, composite node/edge uniqueness constraints,
  parameterized writes, owner checks and payload checks prevent replacement by
  conflicting data. Missing endpoints abort the whole Neo4j transaction.
- A PostgreSQL transaction enqueues frozen metadata with authoritative writes.
  Per-event receipts handle out-of-order commits; sequence high-water marks alone
  are not used as acknowledgement. Bounded leases, batches and persisted retries
  recover missed acknowledgements without duplicate nodes or relationships.
- Exact quote anchors, original mentions, explicit identifier assertions,
  ambiguity, multilingual aliases, competing claims, corrections, lineage and
  operator verification history remain distinct. Event/publication/modification/
  observation/ingestion/validity/revision times are independent; unknowns stay null.
- Authorized PG-backed graph/evidence queries and bounded Neo4j neighborhoods
  extend the existing API. Every material route uses the reader boundary; health
  and lag require admin. No raw download or arbitrary Cypher endpoint exists.
- Rebuilds always create fresh UUID namespaces. No historical graph or evidence
  is deleted. The owner includes database/schema identity, fencing restored copies.

## Executed checks

Rust **1.99.1 stable**, PostgreSQL **17.11**, Neo4j **5.26.32 Community**, Podman
**5.8.7**, podman-compose **1.6.0**. Shared AMD Ryzen 7 7435HS, 16 logical CPUs,
20,139,164 KiB system RAM. The existing graph container uses 256/512 MiB initial/
maximum JVM heap and 256 MiB page cache. Full [environment](environment.json).
No new dependency, system setting or existing credential was installed/changed.

| Command | Actual result / evidence |
|---|---|
| `cargo fmt --all -- --check` | PASS, [log](fmt.txt) |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS, [log](clippy.txt) |
| `cargo test --workspace --locked` | **25 passed**, 21 DB tests ignored by default; [permitted-run log](tests-permitted.txt) |
| `TEST_DATABASE_URL=... NEO4J_PASSWORD=... BACKUP_TEST_CONTAINER=oie_postgres_1 cargo test --workspace --locked --test pipeline --test reliability --test resilience --test temporal_graph -- --ignored --nocapture` | **21 passed**: 3 pipeline, 9 reliability/process, 5 resilience, 4 graph; [log](postgres-neo4j-tests-final.txt) |
| `cargo build --workspace --locked` | PASS, [log](build.txt) |
| `cargo build --release --example graph_benchmark --locked` | PASS, [log](benchmark-build-final2.txt) |
| Actual loopback HTTP smoke | **17 checks passed**, child exited 0; [results](final/http-smoke.json), [safe route logs](final/http-smoke.stderr) |
| `graphify update .` | PASS with documented extractor limits; [log](graphify.txt) |

Total **46 distinct automated tests passed**, zero final failures. Cargo commands
also used `--offline` after dependencies were available. The permitted runner was
necessary for loopback sockets. GitHub CI now provisions both DB services and runs
the integration suites; YAML was parsed locally, but hosted CI was **not executed**.

Graphify updated the separate auxiliary **code** graph to 725 nodes/1,742 edges
without an LLM. Sandbox process restrictions caused sequential extraction fallback;
the optional `tree_sitter_sql` dependency was absent, so 12 SQL files were omitted.
No dependency was installed. PostgreSQL migrations/SQL were exercised directly in
the DB suites; this auxiliary graph is not the OIE evidence graph or its authority.

The graph test functions group multiple assertions. They cover conservative entity
identity and unresolved/candidate states, aliases, exact-quote rejection, source
attribution, positive/negative claims, explicit contradiction links, historical
corrections/reviews, event-time versus as-of filtering, unknown/half-open validity,
repeated observations, refusal to verify repetitions, explicit independent-lineage
review, graph uniqueness and atomic rejection, payload tamper detection, duplicate
replay, four concurrent lease attempts, expiry fencing, missing PG ack after a
successful Neo4j commit, persistent retry and recovery, outage-isolated ingestion,
late lower outbox IDs, transaction rollback, reconstruction and authorization.

The graph crash window is injected by committing Neo4j and deliberately omitting
the PG acknowledgement, then allowing the lease to expire. This is a durable-state
fault test, not a timed SIGKILL experiment of the graph CLI. Existing collection
worker process-termination tests were also rerun successfully. Backup/restore now
includes an actual knowledge claim and verifies restored target ownership fencing.

## Original evidence and real-data reconstruction

The original `oie_phase15_validated_live` DB still has **3 sources, 251 canonical
documents, 261 item evidence records and 6 HTTP archives**. All **nine** original
table fingerprints, including its three applied migration records, match the
pre-change snapshot. No new public source collection was performed in these phases.

The Phase 1.75 isolated restore `oie_restore_phase175_live_20261029_a` received
additive migrations and derived graph metadata. Its **eight historical evidence
table fingerprints** still match the original. **92** protected historical
files/configuration/migrations/fixtures match the preserved archive byte for byte.
The Phase 1.75 gate/report remain unchanged. [Preservation evidence](preservation.json).

The restored real-data history was reconstructed into **two different fresh
namespaces**. Each contains **524 nodes, 792 relationships**, with identical stable
IDs and payload fingerprints. This is the source/revision/document/observation/
evidence graph only; real-world entities or semantic claims were not fabricated.

| Fingerprint | SHA-256 |
|---|---|
| Nodes | `f0f2a6df2feaa41f6248b2b52542ede00481cb5be3b6fce18b92e7088fa8c0f7` |
| Relationships | `35e33240f2bf4d76d2aefd3ec2c55fa4ac5bbb4d498c6068bf44979a65a88cf7` |

The second full debug CLI rebuild/verification took **2.39 s** wall time, with
22,992 KiB client peak RSS; this is one local command, not a recovery SLA.
The first namespace was reverified with actual payload rehashing afterward.
[Comparison](live-rebuild-comparison.json), [first](live-rebuild-a.json),
[second](live-rebuild-b.json), [first reverified](live-verify-a.json),
[resource log](live-rebuild-b.time.txt).

## Synthetic performance measurements

Final reproducible runs follow the [protocol](BENCHMARK_PROTOCOL.md) and
[binary/protocol hash manifest](benchmark-manifest-final.json). Each size has
two publishers, one unique document/evidence/claim per input record, deterministic
opposing/correction/repetition pairs, ten hubs receiving 85% of object references,
15% individual targets, 20% Korean subject aliases, 10% ambiguous and 10% unresolved
subjects. Explicit event dates occur in 10%; no other event date is imputed.
The larger size is **synthetic**, not a real-world throughput result.

Each run projects two fresh namespaces, compares complete IDs/payload hashes and
counts, then repeats pending replay with no additions. The input is quiescent
during comparisons. Logical rates divide unique final counts by complete projection
wall time including PG outbox/lease/receipt work, serialization, transport and
Neo4j matches/writes. They are not isolated database insert rates.

| Metric | 500 documents | 5,000 documents |
|---|---:|---:|
| Resolved entities | 410 | 4,010 |
| Total projected nodes | 2,993 | 29,768 |
| Relationships | 6,416 | 64,016 |
| Ingestion wall s | 0.422 | 3.413 |
| Full annotation wall s | 1.391 | 18.512 |
| New entities/s including all annotation work | 294.7 | 216.6 |
| First projection wall s | 2.195 | 22.916 |
| Unique nodes/s | 1,363.3 | 1,299.0 |
| Relationships/s | 2,922.6 | 2,793.5 |
| First fingerprint verification s | 0.142 | 2.668 |
| Second reconstruction wall s | 2.223 | 24.458 |
| Rebuild fingerprints / duplicate replay | identical / no duplicates | identical / no duplicates |

Five warmups precede **100 sequential samples per operation per size**. p50/p95
are nearest-rank sample percentiles, not confidence bounds or concurrent-load SLAs.
SQL operations below call the repository directly; traversal includes real local
Neo4j HTTP. Auth/audit/HTTP overhead is covered by separate functional checks and
is not included in these read latency measurements.

| Operation, ms | 500 p50 / p95 | 5,000 p50 / p95 |
|---|---:|---:|
| Temporal claim query (as-of + explicit event window, 20 rows) | 4.001 / 4.879 | 5.402 / 6.435 |
| Evidence/provenance lookup | 0.367 / 0.507 | 0.381 / 0.519 |
| Bounded three-hop hub exploration | 8.105 / 9.905 | 8.539 / 9.862 |

**All 100 traversal samples at both sizes were marked truncated.** Bounds were
40 returned nodes, 200 edges, fanout 20, depth three and 3-second client budget.
These are useful bounded neighborhood measurements, not exhaustive multi-hop
reachability costs. No measurements exceeded the configured client budget.

## Storage and resource accounting

Both namespaces and every old test graph remain preserved. PostgreSQL values use
`pg_total_relation_size` summed over schema tables, including indexes/TOAST; base
post-ingestion already includes the transactional graph outbox. This is not an
otherwise-identical no-graph control experiment.

| Storage metric | 500 | 5,000 |
|---|---:|---:|
| PG post-ingestion / before annotations, bytes | 2,441,216 | 15,736,832 |
| PG after annotations, bytes | 6,209,536 | 50,225,152 |
| PG final schema incl. two projection manifests, bytes | 13,099,008 | 117,383,168 |
| PG phase-2 tables incl. indexes/TOAST, bytes | 12,058,624 | 113,082,368 |
| Outbox JSON text bytes | 3,174,124 | 31,760,490 |
| One Neo4j namespace serialized JSON characters | 4,204,838 | 41,953,256 |
| Neo4j whole data-directory apparent-size delta, bytes | 35,274,752 | 229,277,696 |
| Neo4j transaction-directory apparent-size delta, bytes | 0 | 268,612,150 |

Neo4j directory measurements are **`du -sb` apparent file sizes**, not filesystem
allocated blocks or attributable per-document disk costs. They include two new
namespaces, index/log preallocation and checkpoint/allocation effects in a shared
database. Zero log growth does not mean zero log writes. JSON characters are not
UTF-8 bytes or physical size. Detailed relation/kind breakdowns remain in raw JSON.

| Resource metric | 500 | 5,000 |
|---|---:|---:|
| Client user / system CPU s | 2.40 / 0.29 | 21.83 / 1.81 |
| Client measured peak RSS, KiB | 20,172 | 28,448 |
| PG container CPU delta s | 2.383 | 23.825 |
| Neo4j container CPU delta s | 10.862 | 68.624 |
| PG sampled maximum cgroup memory, bytes | 688,672,768 | 1,001,287,680 |
| Neo4j sampled maximum cgroup memory, bytes | 1,534,488,576 | 1,876,287,488 |

`/usr/bin/time -v` measures the client. Server CPU is cgroup usage delta including
background work and sampling overhead. Memory is sampled about every two seconds
(4/34 samples) and includes cgroup file cache/kernel accounting; it is **not** a
server process RSS or exact per-run peak. No counter was reset. Cache state and
previous preserved graphs affect results. One run per size does not establish
scalability, comparative speedup or production capacity; no throughput optimization
was attempted on these results.

Raw final artifacts: [500 JSON](final/benchmark-500.json),
[500 resources](final/benchmark-500.resources.json),
[500 client time](final/benchmark-500.time.txt),
[5,000 JSON](final/benchmark-5000.json),
[5,000 resources](final/benchmark-5000.resources.json),
[5,000 client time](final/benchmark-5000.time.txt).

## Failures, corrections and limits

- The first final ordinary test attempt hit sandbox `EPERM` on three loopback
  fixtures. The [failure log](tests.txt) is retained; the identical command passed
  in the permitted socket environment. It was not hidden or treated as a product
  pass. All DB/socket integrations used the permitted environment.
- Compiler checks caught an omitted borrow and unused imports; Clippy caught two
  manual divisibility expressions in the new benchmark. They were corrected;
  final strict Clippy/build/tests pass without suppressed production warnings.
- Initial two benchmark runs used eight hubs due to pairing/index interaction.
  They remain [500](benchmark-500.json) / [5,000](benchmark-5000.json) artifacts.
  The documented pre-final amendment fixes ten hubs and exact 85% hub share.
  Final verification also recomputes actual payload hashes, with a synthetic
  tamper regression. Only the final runs above support the headline measurements.
- Graph failure tests intentionally retain conflicting/corrupted **test** namespaces
  and schemas for inspection. There is no automatic cleanup; storage grows until
  an explicitly reviewed cleanup operation is authorized.
- All material belongs to one reader trust domain. No per-source/tenant grants,
  internet-facing identity, automated semantic truth checks, automatic graph/PII
  expiry, off-host encrypted backup/PITR or hard Neo4j server query deadlines were
  implemented. Query API 5.26 client cancellation does not prove server cancellation.
- Native Docker, hosted GitHub CI, exact server memory peaks, heavy concurrent
  query load and production disaster recovery guarantees remain unverified.
  Source licenses/access reviews must continue to be maintained by operators.

See [schema and operation contracts](../../GRAPH_SCHEMA.md),
[security](../../SECURITY.md), [retention](../../DATA_RETENTION.md) and
[recovery](../../BACKUP_RECOVERY.md). Original development/live databases were not
upgraded as a deployment; only the verified isolated restore and dedicated test
environments received new migrations. Back up and explicitly migrate the chosen
operational database before starting upgraded service processes.
