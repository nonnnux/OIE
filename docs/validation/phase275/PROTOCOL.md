# Phase 2.75 / Phase 3 shared protocol, before implementation

2026-10-30. Git has no HEAD/commit; independent managed worktrees cannot start from
the current checkout. Preserve the uncommitted workspace instead of inventing an
initial commit. Implement independently testable modules sequentially. No historical
validation file, migration 0001–0006, raw evidence or graph namespace is rewritten.

Track A owns a new `semantic_general` extractor and `evaluation` workflow. The
existing Phase 2.5 extractor remains the frozen CPU comparator. Track B owns
`discovery` parsing, policy-scoped frontier, quarantine response/candidate registry,
reviews and benchmarks. No required AI, GPU or new dependency. Shared integration
edits to library exports, CLI/API, storage trait, integrity/fingerprints and CI occur
only after module interfaces are defined. Migration 0007 belongs to evaluation,
0008 to discovery; applied files are immutable.

Interfaces: interpretation uses the existing SemanticExtractor/Config/Interpretation
contract and immutable evidence IDs. Unknown names create recognition-only catalog
entries without external identity IDs. Automatic identity promotion stays disabled.
Evaluation stores content-grouped sampling manifests, model/config freezes,
predictions and separately attributed annotation/adjudication histories. Empty
independent human gold yields null accuracy and Gate A INCONCLUSIVE, never success.
Assistant-authored synthetic regression labels are separate from public documents.
Freeze the new extractor before authoring fresh held-out synthetic regression rows;
all old Phase 2.5 cases may be development data and are never new held-out gold.

Discovery receives an explicit dated discovery-inspection policy with seed URLs,
origin/path scope, expiry and request/depth/job limits. It follows published links
only. DNS/HTTP use the existing checked-and-pinned HttpCollector. Every robots,
content and retry request reserves the same origin_budgets row used by ingestion.
Separate discovery intents hold next_allowed_at until response/expiry without
changing old fetch FKs/constraints; stale completion cannot shorten a newer slot.
Expired leases cannot publish candidates. Restart can requeue bounded work.

Discovered endpoints enter a separate candidate registry, never sources/source_state.
Collection policy review and disabled registry export are explicit operator steps;
discovery never activates ingestion or its scheduler. License/identity/frequency/
independence are reported hints until separately reviewed. Coverage uses comparable
normalized preview hashes where supported; unknown coverage stays null. Novel URL
does not prove novel content or independent origin.

Gate B: fixture universe fixed after dev parser freeze, valid discovery precision
>=95%, recall >=80% within the declared policy-reachable universe, zero unauthorized
requests/activation, zero duplicate canonical candidates, restart/lease/concurrency
and Retry-After enforcement passing. Report requests, empty results and coverage;
no whole-internet coverage claim. Directory+sitemap-only comparator gets identical
scope/budgets. Retain failures and label any held-out-informed corrections post-hoc.

Gate C: all old/new tests pass; historical file/evidence fingerprints unchanged;
graph replay deterministic; semantic failure does not stop discovery; no unsupported
identity promotion or source activation. Gate B may pass independently of Gate A;
combined semantic readiness cannot pass without independent human ground truth.

CPU workloads: semantic and discovery at two sizes (100/1000 documents/pages where
feasible), baseline comparisons with output/accuracy counts, PG write/query/scheduling
costs, requests, p50/p95, /usr/bin/time client CPU/RSS and server context. Use only
isolated schemas/DBs/namespaces. No required live collection. Public sampling uses
already lawfully preserved evidence, excludes every prior evaluated content hash,
and reports unseen-source coverage honestly. Existing validation scores stay intact.
