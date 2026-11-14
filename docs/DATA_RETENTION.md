# Data retention and preservation

Phase 1.75 implements policy metadata and read-only simulation. **There is no
delete/redact executor, expiry trigger, cascading delete, automatic cleanup or
hold-release command.** A future destructive operation requires a separate,
auditable authorization and explicit operator approval.

## Policies and states

`retention_rules(class, resource, keep_days)` represents raw bodies, normalized
documents, sources, source revisions, evidence, observations, operational audit
logs and derived graph data independently. `NULL` means preserve indefinitely;
zero days makes a resource immediately eligible for review. Values are bounded
to 0–36,500 days. Classes are `preserve`, `standard`, and `short_lived`.

All existing/new sources default to **preserve**, with redistribution **unknown**.
Default standard raw/log periods are 90 days; short-lived raw is seven days and
other non-provenance resources 30 days. Source/revision/evidence metadata defaults
to indefinite preservation in every class. These are technical defaults, not
legal conclusions or publisher permissions.

`source_controls` assigns a class and separately records `redistribution` as
`unknown`, `allowed` or `restricted`, with a review note. Neither retained bytes nor
an `allowed` label makes a resource publicly downloadable. The API still requires
reader authorization; raw bodies have no download endpoint.

Simulation produces `retained`, `eligible_for_review` or `held`, separately from
technical availability (`complete`, `partial`, `unobserved`, `stored`). Eligible
material remains stored. No irreversible action follows a simulation.

An unexpired source/global `preservation_holds` override prevents eligibility.
Holds have a reason, actor, creation time and optional explicit expiry. A global
hold includes operational audit records. Shared normalized content uses all
attributed sources: the longest retention period applies, and any preserve policy
or hold protects that canonical document. Source publication dates never replace
observation/ingestion clocks when computing retention age.

## Operations

Run against a migrated, authorized database; the CLI relies on database/OS
authorization and records policy/hold actions in `audit_events`:

```sh
cargo run --locked -- retention
cargo run --locked -- retention-apply --config config/retention.example.toml
cargo run --locked -- preserve --source fixture-rss --reason 'Preserve synthetic validation evidence'
cargo run --locked -- preserve --reason 'Global preservation override'
```

The example policy names only synthetic CC0 fixture sources. Do not reuse it as
a rights attestation for a real publisher. `GET /retention` needs an admin token
and has no mutation operation. No command removes a hold or historical record.

The report includes record counts, logical payload/row byte estimates, a bounded
100-record candidate preview, policy values, active holds and allocated current
database size. Logical estimates are not disk allocation or reclaimable-byte
promises; allocated database size includes other schemas/indexes. Audit log policy
applies to `audit_events`; stdout/stderr, container/journal logs and backup archives
require a separately managed operator policy. Phase 2 reports knowledge annotations
as authoritative evidence and outbox/projection manifests as graph inventory.
The shared graph simulation conservatively applies all source policies: the longest
duration and any preservation hold protect it. It reports redistribution separately;
it never removes Neo4j data. Actual Neo4j disk allocation is an operator measurement,
not estimated reclaimable storage. The outbox is required for reconstruction.

## Provenance and privacy

The future deletion review must distinguish payload redaction from structural
deletion. Preserve permitted identifiers, original hashes, source revisions,
timestamps and explicit unavailability tombstones so an expired body does not
silently break provenance. Referenced source/evidence/observation metadata cannot
simply be removed. Raw and normalized/graph-derived copies require coordinated
review; a graph must not retain a private payload after its authorized removal.

This phase makes no deletion permission decision. Do not collect unnecessary
personal data or enable a source without reviewing its terms and raw scope.
Restricted local access and private backup permissions reduce exposure but do
not supply encryption, a privacy compliance program or an approved retention SLA.
