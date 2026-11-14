# OIE Phase 0–2.5 architecture

## Phase 2.5 semantic authority (ADR-011, ADR-012)

`semantic::{extract,resolve,store,read}` adds a deterministic CPU catalog/grammar
baseline and replaceable extractor traits inside the existing process. Exact
mention spans, ranked identity candidates, reported claims, correlations and
operator decisions have separate records. No automatic identity promotion,
name-based entity union, AI agent or domain-specific reasoning is introduced.
The measured conservative ranker abstains frequently; this is visible in quality
metrics rather than hidden behind a precision-only claim.

Migration 0006 adds append-only interpretation/decision tables and publication
markers. PostgreSQL remains authoritative. Idempotent extraction checks input,
config and output hashes; reprocessing preserves older versions. Review chains
use advisory transaction locks and explicit predecessor checks. Neo4j uses the
existing official Query API client with bounded semantic outbox snapshots and
isolated UUID rebuilds; old kinds/payloads are unchanged. Resolved semantic entity
wrappers reference original entity IDs instead of changing old graph hashes.

ADR-011 chooses a bounded reviewed catalog and narrow grammar over an unvalidated
large model. This makes supported behavior reproducible but limits open-world
recognition, multilingual claim parsing and recall. Candidate signals are ordinal,
not confidence estimates. Automatic promotion remains disabled without independent
gold. Adding models later requires the same evidence/schema checks and a new
version/evaluation; it is not part of this implementation.

ADR-012 separates transaction recording from committed availability. An authority
transaction writes a pending publication marker; a later statement confirms it
after commit. APIs and graph projection require these confirmations, and pending
work can resume after a crash. This trades a small visibility delay and an extra
SQL transaction for avoiding pre-commit timestamps leaking into historical views.
PostgreSQL/Neo4j never require a distributed commit. Frozen dependency times make
replay deterministic; trusted owner/clock tampering remains outside this boundary.

See [semantic model](SEMANTIC_MODEL.md), [grammar](CLAIM_EXTRACTION.md),
[identity decisions](ENTITY_RESOLUTION.md), [evaluation](EVALUATION.md) and
[actual results](validation/phase25/REPORT.md). Existing Phase 0–2 text below is
historical; the new semantic baseline does not replace preserved raw evidence or
the older explicit knowledge-import contract.

## Phase 2 authority and projection (ADR-009, ADR-010)

The recorded [Phase 1.75 gate](validation/phase175/REPORT.md) passed before Phase 2.
One Rust application still hosts collection, operations and read APIs; the existing
PostgreSQL/Neo4j containers are the only databases. PostgreSQL owns evidence and
append-only reviewed knowledge annotations. Neo4j is a metadata projection rebuilt
from immutable PostgreSQL outbox snapshots, not an independent evidence authority.

`knowledge` validates exact quote anchors, conservative explicit identifier
resolution, ambiguity, claim revisions, lineage declarations and review history.
`projection` builds versioned node/edge payloads, coordinates fenced leases and
per-event receipts, and compares expected manifests. `neo4j` implements bounded,
parameterized official Query API transactions using existing reqwest; no dependency
was added. `graph_read` hydrates authorized provenance and temporal views from PG;
only bounded neighborhoods use Neo4j. The API's reader boundary covers both stores.
The earlier `graph` relationship DTO/trait remains a historical proposal contract;
runtime writes go through validated PG annotations and the outbox.

Migration 0005 adds knowledge/outbox/projection tables, functions and transaction
triggers; it backfills derived snapshots without changing original evidence rows.
Migrations 0001–0004 remain unchanged after application. No destructive graph
rebuild exists: fresh UUID namespaces preserve older projections. Neo4j outages
leave PG ingestion and reads available. A restore cannot publish into its former
graph namespace because owner identity includes database/schema identity.

Temporal recording, event occurrence, source publication/modification and validity
are separate. Unknown dates remain null; names never justify identity merges;
source claims do not automatically become verified facts. Review declarations,
supporting versus contradictory evidence, repetition and source/OIE corrections
remain inspectable history. See [GRAPH_SCHEMA.md](GRAPH_SCHEMA.md) for exact schema,
limits, query semantics, transport tradeoffs and reconstruction procedures.

## Phase 1.75 resilience boundary (ADR-008)

`resilience` implements read-only consistency checks, configurable retention
simulation, source rights/class metadata and preservation holds. `backup` wraps
standard PostgreSQL tools with a shared exported snapshot, private files, checksums
and isolated restoration. `access` supplies separate bearer reader/admin roles;
material is denied without authorization, public sources omit restricted config,
and raw payloads have no API. Local administrative CLI operations rely on database
and OS authorization. No existing login role/credential is changed automatically.

Migration 0004 is additive: `source_controls`, `retention_rules`,
`preservation_holds`, `audit_events`. Existing raw bytes, content IDs/hashes and
source/evidence histories stay unchanged. All sources begin in preserve/unknown
redistribution state. There is no deletion or repair executor. Current diagnostics
check immutable hashes, observation/reference/revision consistency, required times
and migration checksums; failure produces a review plan instead of modifying data.

The latest API behavior above supersedes the historical unauthenticated API
description below. Phase 2 implementation is gated on a recorded successful
Phase 1.75 backup/restore, retention, access and regression validation. See
[Phase 1.75 report](validation/phase175/REPORT.md), [retention](DATA_RETENTION.md),
[security](SECURITY.md) and [recovery](BACKUP_RECOVERY.md).

Historical Phase 1.5 design, 2026-10-28. Scope: manually reviewed public
sources → leased scheduled/manual collection → evidence → normalized documents → read-only search/metrics.
No intelligence domain, entity extraction, fact verification, AI agent, prediction,
or production-scale distributed execution is assumed.

## Boundaries

One Rust workspace, one `oie` crate with a library and CLI binary. Tokio handles
I/O; reqwest handles HTTP; Axum exposes reads; SQLx implements PostgreSQL storage.
Modules are intentionally in one process, not separate services.

| Module | Responsibility | Replaceable boundary |
|---|---|---|
| `config` | Validated TOML source registry, public-access and licensing review | `Registry`, `Source`, `CollectorConfig` |
| `collector` | Bounded HTTP responses, timeouts, checked-address HTTP transport | `HttpCollector` transport |
| `policy` | Public destination validation and per-request DNS checks | `DnsResolver` trait |
| `normalize` | RSS / configured JSON pointers → deterministic content | Pure `normalize` function |
| `pipeline` | robots checks, retry policy, evidence recording, atomic publication | `Repository` trait |
| `storage` | Migrations, transactions, deduplication, parameterized reads | PostgreSQL `PgRepository` |
| `coordination` | Atomic leases, persistent origin budgets and metrics | `Repository` methods and PostgreSQL locks |
| `scheduler` | Due-job execution, recovery, shutdown and bounded DB retry | `tick` and `worker` over `Repository` |
| `api` | Health, source metadata, document search/detail and metrics | Axum router over `Repository` |
| `graph` | Evidence-backed relationship contract only | `GraphStore` trait; no adapter yet |

## Evidence, attribution, and time

* A **fetch is an observation**: requested URL, purpose (robots/content), request
  and receive timestamps, HTTP status or transport failure, selected response
  headers, response bytes, SHA-256, completeness flag, and a machine error code.
  A reserved request intent exists before network I/O. `response_unobserved` means
  no response has been durably recorded; it does not assert that a request reached
  the server. `reserved_at` is DB time; request/receive times are application
  observations. `remote_addr` records the connected peer when available.
* A **document is reported content**, classified `reported_claim`. Ingestion does
  not establish its truth. A canonical document may have many evidence records.
* Each **evidence record** links document → item locator → fetch → ingestion run
  → immutable source-config snapshot. This preserves attribution after registry
  edits, content revisions, repeated observations, and cross-source duplicates.
  RSS GUIDs and configured JSON IDs are identifiers reported by a source, not
  global identity or truth. Item locators refer to positions in preserved input.
  A document UUID identifies canonical content, its normalized hash identifies
  title/body under recipe v1, a source ID identifies a registered publisher endpoint,
  a revision UUID identifies its config, and each evidence UUID identifies one
  observed source item. These identities are deliberately distinct.
* **Verified facts** need an explicit future verification process and supporting
  evidence. **Inferred relationships** need their method/basis and supporting
  evidence. Neither is created by this pipeline. No confidence score is generated.
* `requested_at`, `received_at`/`observed_at`, run times and `first_ingested_at`
  are system observation/record times in UTC. `reported_published_at` and
  `reported_modified_at` are nullable source assertions; they are never filled
  with the collection time. Publication does not establish event/valid time.
  Graph contracts reserve nullable `valid_from`/`valid_to` separately from
  `recorded_at`; no event time is inferred from a publication date.

## Persistence and idempotency (ADR-001)

PostgreSQL is the system of record. Evidence tables: `sources`, `source_revisions`,
`ingestion_runs`, `fetches`, `documents`, `document_evidence`. Operational tables:
`source_state`, `origin_budgets`. Raw bytes are `BYTEA`, hashed exactly
as delivered by reqwest after HTTP transfer framing, with automatic content
decompression disabled. This is an HTTP entity-body archive, not a packet capture.
Only an allowlist of useful response headers is retained; cookies/authentication
headers are excluded. There is no raw-body endpoint in the read API.

Normalization v1 applies Unicode NFC and collapses whitespace to single spaces
in title/body. Markup remains text; no browser executes it. Raw input retains
formatting. SHA-256 covers deterministic JSON serialization of
`[1, normalized_title, normalized_body]`, preventing field-boundary ambiguity.
URLs and source timestamps are evidence metadata, not part of content identity.
Identical title/body across sources share a document while retaining every
attribution. Different title or body creates another immutable content version;
there is no speculative merging or edit-in-place. Hashes prove byte/content
identity under this recipe, not authenticity or truth.

Every HTTP request intent is persisted before network I/O; observed responses are
persisted before parsing/retrying. A pending intent can be completed once; completed
responses cannot be overwritten through the pipeline. All parsed items must
validate before publication. Document insertion, evidence links, and successful
run completion are one DB transaction. Unique content hashes arbitrate concurrent
ingestion. Parse/HTTP failures leave existing documents untouched and preserve the
run and available responses. A DB outage cannot guarantee preservation of newly
received bytes; it never reports successful publication without a committed
transaction. A process crash can leave a `running` audit row; lease recovery
eventually records it as `lease_expired`, never as a success. Raw storage and
evidence grow on each re-collection even when no document is inserted.
History is append-only through the ingestion pipeline, not a tamper-proof archive:
a database owner can still modify it. WORM storage, signatures and restricted
production database roles are outside this phase.

## Access and operational policy (ADR-002)

The registry is operator-controlled and is never writable through the API. Each
source needs an explicit public-access attestation, license/usage description,
and review note. These record operator review; they cannot automatically determine
legal permission. Collect only necessary fields; the entire raw response is
archived, so review its personal-data content **before** enabling a source.
No credentials, custom auth headers, browser automation, or login flows exist.
URLs must be HTTP(S) without embedded credentials, fragments or known credential
query keys. Endpoints and linked URLs are never discovered or crawled recursively.
The operator must review endpoints and terms; the API cannot accept collection
URLs. SSRF controls reject private, link-local/metadata, loopback, multicast,
documentation and other special-use addresses. IPv6 acceptance is conservative.
Every attempt resolves DNS with a timeout, validates every returned address, and
pins a fresh reqwest client to that set. Redirects, automatic reqwest retries,
environment proxies and connection reuse across attempts are disabled. TLS
hostname/certificate verification remains enabled. A public hostname resolving
to loopback fails even in fixture mode; that mode permits only explicitly local
hostnames/literals. This is application defense, not an outbound network firewall.

Before each source fetch, request `/robots.txt` with the OIE user agent. Apply
matching allow/disallow and crawl-delay directives. 404/410 mean absent policy;
authentication failures, other errors, redirects, unsupported encodings, partial
bodies and disallow rules fail closed. Redirects are deliberately not followed;
operators must register the permitted final endpoint. All attempts, including
robots and retries, use persistent origin reservations. Retry only bounded
transient failures with exponential backoff. Honor Retry-After delta/date values;
if its wait exceeds the execution budget, fail and retain origin cooldown in
PostgreSQL. Do not retry earlier to fit a timeout. Invalid/ambiguous Retry-After fails
closed. Timeouts cover response-body reading; byte limits retain marked partial
responses without ingesting them. Content encodings other than identity are
archived but not parsed. `worker` explicitly starts recurring collection;
`ingest` remains a one-shot operation. A source failure does not stop other sources,
but the one-shot CLI returns nonzero if any selected source fails.

API defaults to loopback and refuses non-loopback bindings, returns JSON, supports
GET only, uses bounded document pagination and parameterized literal substring
search. Production authorization is not implemented. Payloads/search terms
are not logged. Database/query failures return generic errors. Raw evidence may
contain personal data despite field minimization; retention, access-control,
encryption, lawful deletion and backup policy are operator responsibilities before
real deployment. Phase 1.5 does not provide a production compliance system.

## Leases and scheduling (ADR-005)

All workers in a coordination group use the **same PostgreSQL database and
schema**. Each worker executes one job at a time; there is no message broker.
Registration atomically updates the current config, an immutable revision, and
source state. Revision SHA-256 covers PostgreSQL's serialized JSONB config, not
document content. Each run freezes both the config snapshot and revision ID.
Lock ordering is source registration → source state → origin budget; publication
and failure always lock source state before its run row.

`scheduled` defaults false. Only worker startup arms enabled sources with a
schedule. One-shot registration/publication cannot create an automatic job.
An already explicitly armed source remains armed across one-shot runs while its
entry stays enabled and scheduled; they share its lease and cannot overlap execution.
Disabling a source revokes/fails its active run and disarms its schedule. Re-enabling
through a one-shot cannot resurrect that owner or rearm the job; restart a worker.
Worker startup registers its
supplied config, so cooperating workers must use consistent registries. Removing
an entry does not delete its persisted job. Disable it explicitly and register
the change. File edits are not watched. DB state persists after workers exit.

```mermaid
stateDiagram-v2
    [*] --> Due: explicit worker activation
    Due --> Running: row lock + leased run
    Running --> Due: committed success / regular interval
    Running --> RetryWait: failure or expired lease
    RetryWait --> Running: due claim + new run UUID
    RetryWait --> Due: attempt limit / regular interval
    Running --> Disabled: config disabled; owner fenced
```

Due jobs are claimed with `FOR UPDATE SKIP LOCKED` and an atomic run insertion.
Heartbeat cadence is lease/3; renewal cannot resurrect expired leases. Every
request reservation and publication verifies the unexpired current owner and
enabled flag. Publication's transaction locks source state; a stale owner cannot
publish after a newer claim. Fetch observations may still be saved for audit,
without publishing documents or clearing a newer request reservation.

Workers reap up to 100 expired leases per tick, recording failed runs and clearing
only matching ownership tokens. Recovery gets a new run UUID. UTC due times,
failure streak and retry attempt persist. Retry delay is equal jitter in
`[base*2^(attempt-1)/2, base*2^(attempt-1)]`, capped at one hour. After
`schedule.max_attempts` total attempts in a failure cycle, retry count resets and
the next regular interval applies; this bounds a retry burst, not all future
collections. HTTP request attempts have a separate bounded policy. Success
schedules the next interval from completion, with no catch-up burst.

SIGINT/SIGTERM cancels collection, drops its in-flight futures, then gives failure
auditing up to five seconds. Unobserved intents remain explicit. If the database
cannot finalize the run, expiry recovery handles it later. Coordination queries
have 15-second statement and five-second connection acquisition limits; a signal
during coordination can wait for that bound. SIGKILL requires no shutdown handler.
DB errors after startup retry with jitter capped at 30 seconds; initial DB/registry
setup errors exit for the operator to fix.

## Persistent origin coordination (ADR-006)

An origin is `(scheme, host, port)`, shared by every source on that origin. A row
lock atomically reserves at most one active request. The durable fetch intent and
reservation commit together **before** DNS or HTTP. Readiness is the latest of:

* Minimum spacing from last activity: the maximum registered source gap and
  observed robots crawl delays.
* `next_allowed_at` and persisted `Retry-After` cooldown.
* Unfinished request reservation expiry plus the minimum gap.

Spacing applies conservatively after response completion as well as reservation;
robots, retries, DNS/connection failures and content all consume slots. A response
transaction preserves bytes and cooldown before releasing its matching slot.
Crash reservations live for the configured HTTP timeout plus five seconds of
persistence safety; successors wait rather than assuming the request was never
sent. `http.max_rate_wait_ms` bounds request-slot waiting (default 30 seconds).
A longer wait fails that run without bypassing the budget. Job backoff can retry later.

Minimum spacing only increases automatically; a stricter newly registered source
also applies to earlier activity. Invalid Retry-After, unsafe/overflowing cooldowns
or ambiguous headers persist `blocked=true` and require operator investigation.
There is deliberately no automatic unblock/reset endpoint. Any reviewed database
repair must preserve audit history and wait out valid server restrictions.

The safety model assumes the database clock is sane and the process/network stack
honors cancellation and request timeouts. Arbitrarily long OS suspension between
reservation and a network send cannot be physically fenced by a database token;
use an outbound enforcing gateway/firewall if stronger guarantees are needed.
Independent databases cannot coordinate one origin. This is bounded, conservative
local-worker coordination, not a production distributed rate-limit service.

## Metrics and quality (ADR-007)

`GET /metrics` computes one PostgreSQL snapshot and derives sets/fractions from it.
It exposes no raw bodies or document text. Values are lifetime totals, not a
windowed monitoring service; full-history queries can become costly with growth.

| Metric | Definition / denominator |
|---|---|
| Attempts / successes / failures / running | Durably leased run rows by state; duplicate rejected claims excluded |
| Success fraction | succeeded / (succeeded + failed); running excluded; zero denominator is null |
| Failure categories | Failed runs grouped by safe machine code, including `invalid_rss`, `malformed_json`, `missing_required_fields`, `schema_changed`, `invalid_timestamp` |
| Fetch attempts / retries | Durable intents plus legacy fetches; retries sum `max(records per run+purpose - 1, 0)`; crash intents may never have reached the wire |
| Latency | Mean/max finished minus started time of completed runs, including waits/retries |
| Unique / duplicate observations | Successful run inserted counts / seen minus inserted; failed batches publish no partial document counts |
| Freshness | DB time minus latest successful run completion compared with configured `freshness_secs`; disabled/never/unconfigured are explicit states |
| Publication delay | First observed source+content pairs with publication dates; future samples counted separately and excluded from mean; missing dates excluded |
| Coverage | Registered, enabled, contacted (any observed HTTP status), successful, stale and missing-document source counts; success fraction uses enabled registered sources |
| Active domains/categories | Distinct domains/categories of enabled registered sources, including never-successful ones |

Fresh collection does not prove fresh publication or a complete feed. `missing_data`
means no persisted document evidence, so an empty but successful feed remains
distinguishable. Publication timestamps are unverified reports. No confidence,
fact verification or internet-wide completeness percentage is produced.

## Migrations and upgrade

`0001_initial.sql` is unchanged. `0002_coordination.sql` adds revision history,
run revision/trigger, fetch reservation/peer metadata, source state and origin
budgets. It backfills source revisions from current source configs and historical
run snapshots without changing original snapshots, bytes, hashes or document IDs.
`0003_explicit_schedule_activation.sql` adds default-off scheduling. SQLx applies
each migration transactionally. Run `oie migrate` explicitly before starting
upgraded workers/API; no command silently migrates the database. Restart workers
after migration to explicitly arm their reviewed schedules. Back up operational
databases before upgrades; no downgrade or automatic deletion is provided.

## Graph driver evaluation (historical ADR-003, superseded by ADR-009)

Evaluated against maintainer documentation on 2026-10-28 (no runtime compatibility
claim is made):

| Candidate | Fit | Limits / decision |
|---|---|---|
| [`neo4rs`](https://github.com/neo4j-labs/neo4rs) | Tokio async; natural fit for an eventual Rust adapter; maintainer README describes 4.4/5.x compatibility | Labs experimental software; released 0.8 docs describe Bolt 4.2 and older tested servers, while repository README describes newer work. Pin a released version and test against the chosen Neo4j image before adoption. |
| [`neo4j` 0.2](https://docs.rs/neo4j/0.2.0/neo4j/) | Documents Bolt 4.4 and 5.0–5.8, sessions/bookmarks | Synchronous API; requires a blocking boundary in Tokio. Community hobby project, not an officially supported Neo4j driver. |
| [Neo4j Query API](https://neo4j.com/docs/query-api/current/) | Official HTTP interface reusable through reqwest | Alternative transport, not a Rust Bolt driver; evaluate server-version and transaction semantics when graph writes are required. |

Prefer evaluating a pinned `neo4rs` adapter first when there is a real graph use
case. Do not install a driver or mirror every document into Neo4j now. Compose
offers Neo4j 5.26 LTS behind the optional `graph` profile; PostgreSQL pipeline and
tests are independent of graph availability. `GraphStore` accepts only explicit
relationships with evidence references, classification, method and temporal
fields. An adapter must validate evidence existence and transaction/idempotency
semantics; the current contract alone does not establish referential integrity
across databases. Neo4j availability is not an ingestion dependency.

## Tradeoffs and future boundaries (ADR-004)

Raw PostgreSQL storage makes evidence and documents transactionally inspectable
without another service. It costs disk and backup size; an object-store adapter
can replace it when measured needs justify that move. Search uses `ILIKE` for
literal language-neutral substrings, not relevance ranking, stemming, fuzzy
matching or an external search service. Large corpora will need a measured index
strategy. Read provenance is capped and includes a total count; full history stays
in PostgreSQL. JSON collection is one configured response with RFC 6901 pointers,
not an API-specific paginator. RSS is RSS, not an automatic website scraper.
No deletions, entity linkage, graph projection or production-scale infrastructure
are implemented in this phase.

Ordinary and DB/process tests use synthetic reproducible inputs. Reviewed live
sources have a separate opt-in smoke command and dated results. Neither fixture
nor bounded live success demonstrates universal source compatibility, continuing
permission, full internet coverage or production readiness. See [source review](SOURCES.md)
and [validation](VALIDATION.md) for evidence and remaining limits.
