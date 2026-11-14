# Semantic authority, schema 1

Phase 2.5 is one CPU-only Rust application. It adds no dependency, AI service,
mandatory model, GPU, or automatic collector. PostgreSQL owns every interpretation
and decision; Neo4j is a reconstructible projection. See [evaluation](EVALUATION.md)
and [actual results](validation/phase25/REPORT.md) before using these candidates.

| Object | Meaning | Authority / provenance |
|---|---|---|
| Document / evidence | Preserved normalized text / original response attribution | Existing PG document, evidence, fetch and source-revision IDs |
| Semantic run | One immutable interpretation of one observed evidence item | Input/config/output hashes, extractor identity/version, schema, revision reason |
| Mention | An exact quoted field range, not an identity | UTF-8 byte offsets, original and NFC lowercase text, context, category candidates, language hint |
| Entity candidate | Catalog identifier hypothesis or recognition-only lexicon entry | Mention, catalog/config fingerprint, ordinal rank and explicit signals |
| Resolution review | Operator's explicit identifier assertion or abstention | Selected candidate, actor, basis, predecessor and recording/publication times |
| Claim | A source-reported candidate interpretation | Subject/object mention references or literal, evidence range, polarity, modality stack, attribution and scope |
| Correlation | Comparison hypothesis, never a truth assignment | Both immutable claims/runs/evidence IDs, comparison version, dependency-review IDs |
| Verification review | Record-time operator attestation, separate from extraction | Named procedure, evidence IDs, basis, predecessor, actor and recording time |
| Identity / lineage review | Reversible identity link / source dependency declaration | Explicit pair, evidence, review basis and immutable history |

Migration **0006_semantics.sql** is additive to migrations 0001–0005. It introduces
`semantic_runs`, `semantic_objects`, review/resolution/identity/lineage/correlation/
verification tables, `semantic_publications`, and `semantic_entity_origins`.
It widens the outbox event-kind constraint without rewriting historical payloads.
The generic object table has fixed mention/candidate/claim kinds and same-run
reference checks in Rust. Immutable output and object hashes are checked by
`integrity`; backup fingerprints include all new tables. Retention remains a
non-destructive inventory that conservatively inherits source restrictions/holds.

Run IDs derive from evidence/input/config/method/version/schema and revision
metadata. Object IDs include the run and immutable local span/interpretation ID.
Review IDs include the complete explicit decision. Repeating identical work is
idempotent; changed output under the same run identity is refused. A changed
extractor or config uses `extractor_revision`; corrected content of the same
source item uses `source_correction`. Neither overwrites the earlier interpretation.
Use `/semantic/revisions?run_id=...&compare_with=...` for bounded added/removed counts
and samples; this is an interpretation comparison, not a truth verdict.

## Time and committed availability

Event time, reported publication/modification, actual observation, ingestion,
interpretation recording, validity, correction and review remain distinct. Unknown
times stay null. A year is a half-open validity interval, not an invented event
instant. Only a supported exact day creates an event time.

Every semantic mutation records a publication intent in its authority transaction.
After that transaction commits, a separate SQL statement confirms its availability.
`recorded_at` and the stored nominal `available_at` alone cannot prove public
availability before commit. The API requires a confirmed marker and uses the later
boundary; projection also requires confirmed dependencies and floors node/edge
knowledge times at those boundaries. A crash can delay visibility, never backdate it.
`semantic-publish --limit 100` and the projector resume pending confirmations.
Confirmation is set only once by application code. A trusted DB owner can alter
tables/clocks; this is not cryptographic tamper-proofing.

`as_of` filters availability, including later reviews/resolutions/verification and
new semantic entities. A review added today cannot enter yesterday's view merely
because its source reports a past publication date. Revisions are separate records:
claim queries include all visible versions, not an implicit latest-version truth.
`event_from`/`event_to` are half-open filters over explicit event instants; unknown
events and year-only intervals are excluded. Inspect validity separately.

`SemanticExtractor` and `ClaimExtractor` are optional future adapter boundaries.
Adapter outputs must pass bounded schema, exact evidence-span/reference, normalized
text, temporal and unit-conversion checks before atomic persistence. Span validation
does not prove semantic correctness. No model backend or prompt execution exists.

Limits: 1 MiB interpretation input, 128 mentions/claims, 1,024 candidates, eight
candidates per mention, 256 catalog entries/32 aliases each. Oversized work is
rejected without partial semantic publication; split it explicitly. Administrative
JSON input is bounded at 4 MiB. SQL transactions have a 15-second statement timeout.

## Authorized query surface

GET-only `/semantic/{runs,mentions,candidates,entities,claims,correlations,
resolutions,identity-history,lineage,versions,revisions,verifications}` and supported
detail routes require the existing reader/admin token. Results expose evidence IDs,
source references and interpretation/review status. Existing `/graph/evidence/{id}`
supplies selected provenance; raw response bodies have no HTTP endpoint.

Default limit 20, maximum 100; offset maximum 10,000, query maximum 256 characters.
Fixed parameterized SQL, escaped literal text search, no SQL/Cypher passthrough.
Unknown fields fail with 400. `entity_id` searches candidate identifiers and explicit
resolution history, so returned claims can still involve unresolved hypotheses.
Entities expose bounded aliases grounded in the latest visible resolution for each
mention. Review history does not physically union entities or rewrite old IDs.
Material shares the existing single reader trust domain; see [security](SECURITY.md).
