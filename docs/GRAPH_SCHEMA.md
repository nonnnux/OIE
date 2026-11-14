# Temporal evidence graph (projection schema 1)

## Phase 2.5 extension (semantic schema 1)

Migration 0006 introduces semantic outbox events alongside the original schema-1
records. Original IDs, payloads, migrations and namespaces stay intact. New kinds:
SemanticInterpretation, SemanticMention, EntityCandidate, SemanticClaim,
SemanticReview, ResolutionReview, IdentityReview,
SourceDependencyReview, CorrelationCandidate, CorrelationReview,
SemanticVerificationReview and ResolvedSemanticEntity. The last is a wrapper whose
`semantic-entity:<original-entity-id>` references the original identifier assertion;
it does not alter an old Entity node's time or content hash.

Prepared semantic GraphBatch snapshots include the semantic schema version and
explicit publication dependencies. Interpretations/mentions/candidates/claims are
projected only after an explicit run approval; later rejection is another review,
not deletion. Nodes retain method/version/config/input references and exact evidence
spans. EXTRACTED_BY, REFERS_TO, ASSERTED_BY, RESOLVES_TO, ASSESSES, SUPPORTED_BY,
SUPERSEDES and RETRACTS edges preserve the decision/evidence path. Identity merge
reviews remain reversible links between wrappers; they never coalesce nodes.
Inspect the latest applicable review before treating an interpretation as accepted.

No auto-extracted edge asserts real-world identity or factual ownership. Candidate
correlations retain unresolved truth and lineage declarations. Verification is a
separate operator-procedure record, never an update to a claim's original status.
The graph is useful for evidence navigation, not a truth oracle.

Publication markers are confirmed in a statement after the authority commit. The
projector resumes pending confirmations, waits for every dependency, and floors
semantic node/edge knowledge times at confirmed availability. Frozen times make
rebuilds deterministic. Earlier graph recording semantics remain unchanged; semantic
wrappers avoid changing their historical hashes. See [time model](SEMANTIC_MODEL.md).

Semantic batches are bounded at 2,000 nodes / 4,000 edges / 4 MiB, including an
additional envelope size check. Existing leases, stale-worker fencing, per-event
receipts and content-hash conflict checks apply. A Neo4j commit followed by a PG
acknowledgement crash is safely retried; no cross-database atomic commit is required.
`graph-rebuild` always allocates a fresh UUID namespace. Restore owner fencing still
prevents a restored database from publishing into its former namespace.

All traversal endpoints retain reader authorization, fixed statements, fanout/
depth/result limits and the same restricted reader trust domain as PG evidence.
Semantic review histories are available through bounded `/semantic/*` routes;
there is no unrestricted Cypher API. The older Phase 2 material below remains the
base contract and historically reported transport evaluation.

PostgreSQL is authoritative. Neo4j contains reconstructible metadata and explicit
annotations; ingestion never calls Neo4j. Phase 1.75's recorded
[gate](validation/phase175/gate.json) passed before migration 0005 was implemented.
There is no LLM, name-based identity merge, unconditional extracted fact, private
identity inference, forecasting or domain-specific ontology.

## Transport decision (ADR-009)

The [Neo4j Query API](https://neo4j.com/docs/query-api/current/) is the selected
transport, using existing async reqwest and fixed parameterized statements.
It supports an implicit atomic transaction per request and is enabled by default
since Neo4j 5.25. The implementation was tested against **5.26.32 Community**.
[neo4rs](https://github.com/neo4j-labs/neo4rs) fits Tokio but remains Labs
experimental; [neo4j 0.2](https://docs.rs/neo4j/0.2.0/neo4j/) documents newer Bolt
versions but has a synchronous boundary. Avoiding another driver dependency is
appropriate for these bounded writes/queries. This supersedes the Phase 1.5
preference to evaluate neo4rs first; it is not a claim that Bolt drivers fail.

The client accepts loopback IP literals, no embedded URL credentials, redirects
or proxies. Basic credentials come from `NEO4J_PASSWORD`, optional `NEO4J_USER`
(default `neo4j`), `NEO4J_HTTP_URL` (default `http://127.0.0.1:7474`) and
`NEO4J_DATABASE` (default `neo4j`). No credentials appear in logs or graph payloads.
Single requests have a 5-second client timeout and 2-second connection timeout.
Per-query `maxExecutionTime` is **not available in 5.26**; that Query API option
was added in 2026.04. Client cancellation does not prove server cancellation.
Operators need separate server resource controls before serving hostile load.

## Stored objects and meaning

All nodes have label `OIERecord`, properties `namespace`, `id`, `kind`,
`schema_version`, `known_at_us`, `payload_sha256`, and `payload_json`. All edges
use `OIE_LINK` with a `kind`, immutable payload and provenance. Common physical
labels/types keep queries fixed and allow one composite uniqueness constraint
for nodes and one for relationships. `OIEProjection` owns each UUID namespace.
Node `(namespace,id)`, edge `(namespace,id)` and projection `namespace` are unique;
`(namespace,kind)` is indexed. This favors correctness and replaceable storage
over a separate dynamic Neo4j label/type for each concept.

| Kind | Meaning and origin |
|---|---|
| Source | Stable registry ID; PostgreSQL registration time, no mutable current configuration |
| SourceRevision | Immutable reviewed configuration hash/name/category and revision recording time |
| Document | Canonical normalized content ID/hash/version/status; no title/body in Neo4j |
| Observation | An actually completed HTTP response attempt, including recorded partial/failure responses |
| Evidence | Item/document/fetch IDs, source-reported publication/modification dates and observation time |
| Mention | Original text, language/category, evidence ID, resolver method and resolution state |
| Entity | Explicit identifier assertion, first name/evidence; aliases remain separate mentions |
| Claim | Source-attributed reported claim, inferred relationship or candidate with temporal scope and evidence pointer |
| VerificationReview | Explicit DB operator attestation with state, evidence IDs, actor and recording time |
| Event | Explicitly annotated reported event with a supported event time/key and evidence ID |

A pending `response_unobserved` request intent is retained in PostgreSQL but is
not projected as an observed response. No event time is inferred from publication
or collection time. No direct organization-to-organization factual supply edge is
created. Inspect the Claim and its evidence instead.

| Edge kind | Direction / provenance |
|---|---|
| HAS_REVISION | Source → SourceRevision; registry snapshot basis |
| COLLECTED_FROM | Observation → SourceRevision; direct HTTP observation ID |
| PUBLISHED_BY | Document → Source; a separate evidence-backed edge for each observed item |
| SUPPORTED_BY | Document/Claim/Entity/Review → Evidence; evidence ID and basis |
| OBSERVED_IN | Evidence → Observation; evidence ID |
| ASSERTED_BY | Claim → attributed SourceRevision; supporting source evidence ID |
| DERIVED_FROM | Claim → Document or reported Event → Claim; evidence ID |
| CONTRADICTED_BY | Claim → explicitly annotated contradictory Evidence; disagreement is not a truth verdict |
| REFERS_TO | Claim → Mention/Entity and resolved Mention → Entity; role, evidence ID and resolution state |
| SUPERSEDES | New Claim → older Claim; evidence and `source_correction` or `analysis_revision` basis |
| ASSESSES | VerificationReview → Claim; reviewed evidence IDs |

Observation edges express collection activity; registry edges express configuration
history. Substantive links carry evidence references. First entity evidence remains
in its immutable payload; its supporting edge is emitted with the first anchored
entity creation. Reconstruction replays the full history, preserving that origin.

## Authority and conservative annotation

Migration 0005 adds `knowledge_entities`, `knowledge_mentions`, `knowledge_claims`,
`knowledge_claim_mentions`, `knowledge_support`, `knowledge_reviews` and
`knowledge_events`. Original source/document/evidence tables and migrations are
preserved. Imports add history atomically and cannot overwrite existing evidence
annotations. Direct administrative SQL remains trusted and requires operational
controls; these are not tamper-proof tables against the DB owner.

`knowledge-import --input reviewed.json` accepts `{"claims":[...]}`. Each claim
needs `source_id`, `external_key`, `subject`, `predicate`, `object`, `polarity`,
`method` and 1–16 `evidence` anchors. A mention has `text`, arbitrary `category`,
optional `language`, optional `identifier:{namespace,value}`, and optional
`candidates:[{namespace,value}]`. An anchor has an existing evidence UUID and an
exact `quote` from the normalized v1 title or body. Both original subject/object
mentions must occur in the attributed source's primary supporting quote. The
predicate, event time and interpretation are reviewed operator annotations,
**not** semantically validated by substring matching. The operator must examine
the full evidence; exact quotation is necessary but insufficient to prove truth.

Unresolved names create mentions only. Explicit multiple candidates remain
ambiguous and create no resolved entity. Identifier validation checks syntax and
namespace, not external ownership or real identity. HTTPS namespaces are accepted;
`fixture` is restricted to explicitly local synthetic evidence. The same explicit
identifier yields a deterministic entity ID; similar names never do. Multilingual
aliases are evidence-backed mentions linked to that identifier. `EntityResolver`
and `MentionExtractor` are replaceable interfaces. The literal catalog extractor
is opt-in deterministic input, never a default claim or relationship extractor.

`assertion_type` is `reported_claim` (default), `inferred_relationship` or
`candidate`. Verification is separate append-only review history: `unverified`,
`uncertain`, `disputed`, `independently_verified`. The last requires an explicit
review, at least two different sources and two explicitly reviewed independent
lineage keys; it does not arise automatically from article counts. `repetition`
requires an original evidence reference and review basis and never independently
corroborates a claim. Unknown independence stays unknown. There are no confidence
percentages. Operator attestations are inspectable assertions, not automated proof.

Claim IDs hash versioned source/key, primary content hash and semantic annotation
fields, independent of a repeated fetch's evidence UUID. Reobserving the same
annotation adds evidence/mentions without duplicating the claim. Source corrections
and OIE analysis revisions require a new ID, the same source/key, an older claim
reference and an explicit revision reason. Historical records remain available.

## Independent time dimensions

| Time | Storage / filter |
|---|---|
| Source publication/modification | `document_evidence.reported_*`; unverified source reports |
| Event occurrence | nullable claim/event `event_time`; only explicit annotation |
| OIE observation | fetch `received_at`, evidence `observed_at` |
| Ingestion | document `first_ingested_at`, successful run `finished_at` |
| Validity | nullable `valid_from`, `valid_to`; half-open `[from,to)` |
| Revision/annotation | immutable `recorded_at`, support link and review recording times |

All persisted times are UTC. Unknowns are JSON null, never publication-derived
event dates or fabricated temporal bounds. `as_of` uses OIE recording/knowledge
times, independently of `event_from`/`event_to`. Entity aliases and reviews added
later do not leak into earlier as-of results. `valid_at` excludes unknown bounds.
Correction history is retained, and `superseded_as_of` only reflects corrections
recorded by that cutoff. These are recorded application timestamps, not exact
MVCC commit timestamps or proof of when a human knew something.

Neo4j `known_at_us` is a flat UTC microsecond recording boundary for bounded
historical traversal. SourceRevision uses the earlier of recording time and a
historically frozen run's start time, accommodating Phase 1.5 revision backfills.
Evidence uses the successful run's finish; Documents retain their creation time.
Claim/support/review edges use their own annotation recording time. Publication,
validity and event semantics remain separate payload fields; neighborhood `as_of`
does not mean an event-time traversal.

## Outbox, recovery and rebuild (ADR-010)

Source revision, terminal HTTP response and successful-run triggers enqueue frozen
metadata snapshots **inside PostgreSQL's transaction**. A failed transaction cannot
publish evidence events. Reviewed annotations also enqueue bounded deltas in their
transaction. No two-database atomic commit is assumed.

Projection leases are per namespace, fenced with a UUID token and expiry. Batches
are bounded by 100 events (worker uses 50), 2,000 nodes, 4,000 edges and 4 MiB
encoded payload. The worker applies one atomic Neo4j transaction, then checks its
still-valid PostgreSQL lease before adding receipts/manifests. An ID with different
immutable payload, a foreign namespace owner or a missing endpoint aborts the
Neo4j transaction. A successful Neo4j commit followed by failed/missing PG ack is
replayed idempotently. Expired workers cannot acknowledge. Failed projections
preserve receipts/pending events and persist jittered retry delay capped at 30s;
continuous workers keep retrying rather than discarding an event.

Every `(namespace,outbox_id)` has its own receipt. `checkpoint_id` is informative,
**not** an exclusive `id > checkpoint` filter: PostgreSQL sequence allocation is
not commit ordering. Late lower IDs remain pending and are eventually projected.
Expected immutable objects/hashes are stored in `projection_objects`.

```sh
# Configure local Neo4j credentials securely; start the existing graph Compose profile.
cargo run --locked -- graph-target --label reviewed-evidence-v1
cargo run --locked -- graph-project --namespace RETURNED_UUID --once
cargo run --locked -- graph-verify --namespace RETURNED_UUID
# Continuous projector, independently from the ingestion worker:
cargo run --locked -- graph-project --namespace RETURNED_UUID
# Full replay/reconstruction, always into a fresh isolated UUID namespace:
cargo run --locked -- graph-rebuild --label reconstructed-v1
```

`--once` drains currently due work; busy/backoff targets can still be pending.
Check health and `graph-verify`, which requires zero pending events and matching
node/edge ID+payload hashes. Verification should run with a quiescent projector;
Neo4j payload hashes are recomputed from actual JSON and checked against physical
IDs, kinds, recording times, schema versions and relationship endpoints.
PG and Neo4j reads are not a joint snapshot. Rebuild the same frozen input twice
and compare fingerprints; namespace IDs are deliberately excluded. No delete,
reset, automatic repair or destructive rebuild command exists.

The owner fingerprint includes PG graph identity, database name and schema. A
restored/copied target must not write to the old namespace; create a fresh target.
Outbox and annotations are included in backups. The preserved outbox is the
schema-v1 reconstruction log; deleting/pruning it would invalidate this workflow
and needs an independently reviewed replacement snapshot/migration plan.

## Authorized bounded reads

All graph/evidence reads require the same reader/admin token as document contents;
no raw response endpoint exists. PostgreSQL hydrates claims and source snapshots.
This phase is one material trust domain, not per-source/tenant authorization.
Do not host differently authorized evidence together. `namespace` is an isolation
and reconstruction boundary, not an independent authorization grant.

| GET route | Parameters / behavior |
|---|---|
| `/graph/entities`, `/graph/entities/{id}` | `q`, `source`, `as_of`, pagination; aliases capped at 20 |
| `/graph/claims`, `/graph/claims/{id}` | `q` on predicate, `source`, `as_of`, `event_from`, `event_to`, `valid_at`, `published_before`, pagination |
| `/graph/evidence/{uuid}`, `/graph/observations/{uuid}` | `as_of`; metadata and frozen source snapshot, no raw body |
| `/graph/claims/{id}/contradictions` | `as_of`, pagination; explicit evidence links and related claim IDs |
| `/graph/changes` | required `from`, `to`, optional `source`, pagination; annotation changes in `(from,to]` |
| `/graph/neighborhood/{graph-id}` | `namespace` or `OIE_GRAPH_NAMESPACE`, `as_of`, depth 1–3, node limit 1–100 |
| `/projection/health` | **admin**; namespace/default, pending count, oldest age, lease/retry state, expected/actual counts and availability |

Pagination is `limit` 1–100 (default 20), `offset` 0–10,000; literal query ≤256
characters; unknown query fields reject. Claim provenance includes total count
and at most 20 anchors. Field support is route-specific as listed above; Neo4j
namespaces do not filter authoritative PG lookups. No arbitrary Cypher is accepted.
Graph IDs are `source:<registry-id>`, `revision:<uuid>`, `document:<uuid>`,
`observation:<uuid>`, `evidence:<uuid>` or deterministic `entity/mention/claim/
review/event/edge:<sha256>`.

Neighborhoods return nodes, evidence-bearing edges, discovered paths and
`truncated`. Limits are 20 neighbors per expanded node, 200 returned edges and a
3-second client traversal deadline. `truncated` conservatively flags possible
fanout loss. Results are bounded explorations, not exhaustive reachability or
factual relation paths. The API verifies PG namespace ownership before traversing.
Neo4j failure yields 503 for neighborhoods, while PG-backed reads and ingestion
remain available. Health reports lag; counts alone do not establish hash integrity.

## Retention, security and remaining boundaries

Authoritative annotations follow evidence retention. Outbox/manifests are derived
graph inventory. Dry-run conservatively applies all source policies and any hold
to shared graph data; redistribution remains separate from physical availability.
Neo4j contains original mention/claim text and must remain restricted even though
document bodies are not copied. Future expiry needs reviewed provenance tombstones
and graph invalidation. No removal currently executes.

Read [security](SECURITY.md), [retention](DATA_RETENTION.md),
[backup/recovery](BACKUP_RECOVERY.md) and actual
[Phase 2 validation](validation/phase2/REPORT.md). Larger corpora, per-source
authorization, semantic truth assessment, federated identity, distributed writes,
hard server query deadlines and automated extraction are outside this phase.
