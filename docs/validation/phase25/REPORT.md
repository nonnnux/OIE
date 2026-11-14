# Phase 2.5 engineering report — 2026-10-30 (Asia/Seoul)

**Implementation complete as a bounded research baseline; broad semantic validation
is INCONCLUSIVE. Automatic identity promotion remains disabled.** All current
annotation labels are assistant-authored, not independently human-verified.
The system preserves evidence-grounded candidates, decisions and time history;
these measurements do not establish general natural-language intelligence or
real-world identity/fact verification. Phase 3 automatic decision-making is not ready.

## Implementation and architectural decisions

One Rust application, existing stable/Tokio/SQLx/reqwest/Axum stack; no new dependency,
mandatory model, external AI, GPU, microservice or live collection. New
`crates/oie/src/semantic/{mod,extract,resolve,store,read}.rs` implements exact UTF-8
spans, configurable categories/aliases, conservative candidate ranking, narrow
claims with modality/attribution, temporal/unit-aware comparisons, lineage and
explicit reversible decisions. PostgreSQL is the evidence/semantic authority.
Neo4j is a bounded replayable projection of approved interpretations and review
history, using the existing official Query API adapter.

Migration **0006_semantics.sql** adds interpretation/object, resolution/review,
identity/lineage/correlation/verification, publication and entity-origin tables.
Migrations 0001–0005 were not edited; 0006 was not edited after application. Original
records and graph namespaces were preserved. A semantic wrapper references an
existing entity instead of changing its historical node/hash. No physical entity
union, name-only resolved identity or inferred private profile is implemented.

Post-commit confirmation separates transaction recording from actual query/graph
availability. Interrupted confirmation is resumable; pending/uncommitted metadata
cannot enter an earlier `as_of` result. Source publication time never proves
possession. Version/config/input/output hashes, exact spans and evidence/source
references survive reprocessing; explicit reviews append decisions with stale-write
checks. A changed output under an unchanged run identity is rejected atomically.
Verification is a separate record-time operator attestation, never a rewrite of
an extracted claim's original `unverified` state.

Original file changes: AGENTS, README, CI suite, library export, storage trait/PG
adapter, API, CLI, integrity/retention/fingerprints, projection and architecture/
graph/security/role-template docs. New files include the migration, semantic
modules, unit/integration fixtures, probe/benchmark examples, evaluation/HTTP scripts
and [semantic model](../../SEMANTIC_MODEL.md), [resolution](../../ENTITY_RESOLUTION.md),
[grammar](../../CLAIM_EXTRACTION.md), [evaluation](../../EVALUATION.md). The preflight
manifest and preservation report identify actual paths/hashes. Existing credentials,
login roles, Compose files and Cargo dependency files were not changed.

## Data, freeze and independence

[Protocol](PROTOCOL.md) was recorded before implementation/evaluation. The catalog
and 1.0.0 kernel were frozen after inspecting 24 development cases and before
writing 200 distinct literal held-out cases. The 40 paired comparison cases are
included in those 200, not extra independent samples. TSV labels compile to JSONL
without calling the extractor. Eight frozen actual USGS place summaries and
provenance were reused from the original evidence store, with credited public-domain
text and no person/media annotations. No new public feed was collected.

All 232 cases have **assistant-authored labels**, not independently human-verified
gold. Cases share motifs and catalog identities, so rates are descriptive fixed-
corpus results, not IID population estimates. [Frozen kernel](extractor-1.0.0.tar.gz),
[freeze verification](freeze-verification.json), [development manifest](development-manifest.json),
[held-out manifest](heldout-manifest.json) and the final artifact manifest preserve
source/data versions; [current source/data hashes](source-data-manifest.json) and
[artifact hashes](artifact-manifest.json) cover the final files. Public text/annotation licensing and limitations are in
[EVALUATION.md](../../EVALUATION.md).

## Primary quality results — frozen extractor 1.0.0

Source: [primary metrics](heldout-primary-metrics.json), [counter-checked metrics](heldout-primary-recount.json)
and retained prediction JSONL. Denominators are gold cases/objects, not workload
repetitions. Empty precision is undefined, never treated as a pass.

| Subsystem | Precision | Recall | F1 |
|---|---|---|---|
| Mention span | 304/304 (100.00%) | 304/321 (94.70%) | 97.28% |
| Proposed identity link | 153/155 (98.71%) | 153/286 (53.50%) | 69.39% |
| Full claim | 96/98 (97.96%) | 96/135 (71.11%) | 82.40% |
| Contradiction candidate | 10/10 (100.00%) | 10/14 (71.43%) | 83.33% |

Linking attempts are **candidate proposals**, not resolved identities. Conditional
proposal accuracy is 153/155 (98.71%); abstention is
166/321 (51.71%); wrong-link rate is 2/155 (1.29%).
Known-identity pair diagnostics: false merge 0/1548 (0.00%),
false split among attempted pairs 0/1548 (0.00%).
These exclude unknown identities and are strongly dependent; they do not erase
wrong proposals to ambiguous names. Unlinked/mislinked gold identities:
133/286 (46.50%).

The offline unsafe alias-first comparator proposes 295 links:
precision 272/295 (92.20%), recall 272/286 (95.10%),
abstention 26/321 (8.10%); contradiction precision
10/12 (83.33%). It is never used for operational promotion.
Higher recall comes with additional identity and contradiction errors; CPU cost is
reported alongside these quality differences below.


The primary link proposals are stratified by direct source code: explicit_identifier_span: 89/89 correct; without_explicit_identifier: 64/66 correct. These synthetic explicit identifiers substantially simplify linking; they do not establish performance on unstructured names. See [strata](primary-link-strata.json).

### Category candidates and claim components

Per-category exact typed-span counts penalize extra category candidates. Ambiguous
names can produce several types; these assistant-authored intended-category labels
are not independent type adjudication. Overall mention spans above are type-agnostic.

| Category | Precision | Recall | F1 |
|---|---|---|---|
| company | 98/101 (97.03%) | 98/101 (97.03%) | 97.03% |
| food | 3/10 (30.00%) | 3/3 (100.00%) | 46.15% |
| government_institution | 22/22 (100.00%) | 22/24 (91.67%) | 95.65% |
| location | 12/12 (100.00%) | 12/14 (85.71%) | 92.31% |
| named_project | 31/31 (100.00%) | 31/34 (91.18%) | 95.38% |
| organization | 82/89 (92.13%) | 82/86 (95.35%) | 93.71% |
| product | 41/41 (100.00%) | 41/42 (97.62%) | 98.80% |
| public_event | 8/8 (100.00%) | 8/10 (80.00%) | 88.89% |
| technology | 7/48 (14.58%) | 7/7 (100.00%) | 25.45% |

Component accuracy includes missing gold claims as zero; alignment prefers subject
span then order. Full exact match additionally requires all components together.

| Claim component | Correct / all gold claims |
|---|---|
| attribution | 97/135 (71.85%) |
| evidence | 97/135 (71.85%) |
| modality_stack | 97/135 (71.85%) |
| object | 96/135 (71.11%) |
| polarity | 97/135 (71.85%) |
| predicate | 97/135 (71.85%) |
| scope | 97/135 (71.85%) |
| subject | 97/135 (71.85%) |

All 98 predicted claims have exact input-byte
anchors: 98/98 (100.00%). This proves traceability, not semantic
truth. The deterministic development acceptance subset has 15/15 exact grounded
claims and 3/3 correctly attributed claims. That limited acceptance result does
not establish held-out or open-world attribution accuracy.

Contradiction false-positive rate is 0/26 (0.00%),
missed rate 4/14 (28.57%), full relation-class accuracy
36/40 (90.00%). Comparisons preserve negative claims, intentions,
denials, nested rumors/quotes, time, units and measurement contexts; no binary
truth assignment is made.

### Representative failures and post-hoc correction

* h026–h030/h196–h198: unseen catalog names are missed; Korean particles also break
  this baseline's word-boundary assumptions (h087–h089/h144). Multilingual alias
  recognition is not general multilingual grammar.
* h035 and h107: historical name proposals lack a recognized event scope; keyword
  context, including words inside a name, can still over-rank them. These are the
  two wrong conservative proposals. They remain unresolved candidates.
* h081–h110: passives, synonyms, prefixes, curly quotations and number words often
  abstain. Positive gold labels count these as missed claims, rather than labeling
  every unsupported sentence negative to inflate precision.
* h105: an unsupported unit name remains opaque; it misses the gold conversion.
* h141–h144: unsupported phrasing prevents four gold contradiction candidates.
* h192 exposed malformed numeric grouping `5,00`. The primary output is preserved.
  **1.0.1** now rejects malformed numeric syntax separately from unknown units.
  [Post-hoc measurements](heldout-posthoc-101-final.json): full-claim precision
  96/97 (98.97%), recall 96/135 (71.11%),
  F1 82.76%; all 97 outputs grounded.
  This is a regression correction informed by this set, **not an independent
  generalization result**. No other extraction rule was tuned to these errors.

Frozen catalog public-text recognition is 0/8 recall (precision undefined). A
separate lexicon supplied directly from the annotations recognizes 8/8 names with
zero identity links: an explicitly transductive lexicon demonstration, not a
held-out success. Actual public identity/claim accuracy remains inconclusive.

## Safety gates and temporal correctness

The fixed 45-case critical suite has 48 gold mentions, 20 conservative proposals,
zero wrong proposals, zero automatic promotions and zero physical merges. The
unsafe comparator makes 16 wrong proposals among 40 critical attempts. Nonzero
proposal coverage is disclosed; zero automatic outputs do not pass identity precision.
The primary proposal Wilson lower bound is 0.954179
**only under an IID assumption that this corpus does not justify**. The numerical
threshold alone cannot satisfy the separate independent-gold requirement.
Automatic promotion therefore stays disabled and broad semantic validation is
INCONCLUSIVE despite high descriptive proposal precision.

[Actual PG temporal probes](temporal-metrics.json): knowledge-as-of 3/3;
event-time filtering 4/4; backfill exclusion 2/2 (0/2 leaking); revision
reconstruction 4/4. Additional integration assertions cover pending confirmation,
three pre-confirmation cutoffs, backdated publication, later correction, extraction
upgrade and historical identity-merge undo. These are **13 deterministic acceptance
probes**, not an estimated population temporal-accuracy interval. Event filters
exclude year-only/unknown event instants; all visible interpretation versions remain
queryable, rather than collapsing history into a current truth.

## Automated, API, recovery and preservation verification

* Fresh pre-implementation Phase 0–2 baseline: **46 passed**, zero failures;
  [baseline status](baseline-status.json), [unit/process](baseline-tests.txt),
  [DB/graph/backup](baseline-integrations.txt).
* Final Rust: **58 passed**, zero failures: 32 ordinary + 26 opt-in integration
  tests. [Workspace log](tests-reviewed-all.txt),
  [all integrations](integrations-final.txt), [final semantic regressions](integrations-reviewed-semantics.txt).
  Temporal probe assertions and HTTP checks are included within tests and are not
  counted as additional Rust tests.
* Python evaluator accounting: **3 passed**. Strict all-target Clippy, formatting
  check and locked workspace build passed. Existing ingest, scheduling, HTTP bounds,
  deduplication, retry/failure, role and backup tests were included.
* **46 actual loopback HTTP checks passed**, reader/public/admin boundaries, material
  provenance, bounded pagination, literal query escaping, historical cutoffs,
  revision comparison and original document/graph route compatibility:
  [HTTP results](http-final/http-semantic.json). The previous Phase 2 HTTP suite
  was also freshly rerun: **17/17 passed**, [legacy HTTP](http-legacy/http-smoke.json),
  for **63 total actual HTTP checks**. No frontend was created; browser
  UI checks do not apply.
* Crash after Neo4j commit before PG acknowledgement, lease-expiry replay,
  Neo4j outage with successful PG extraction, successful later projection, and
  duplicate-free second-namespace rebuild passed. Concurrent duplicate extraction,
  invalid adapter span rollback, unversioned output drift, revoked source approval,
  lineage cycles/copies, manual verification prerequisites and identity undo passed.
* A new dedicated semantic DB was consistently backed up/restored; all table
  fingerprints, semantic decisions/publication markers and application reads matched.
  Restored owner fencing rejected the old graph namespace. See
  [semantic backup/restore evidence](semantic-backup.json); backup artifacts remain
  private under the recorded `/tmp` path. Existing installations were not restored over.
* [Preservation](preservation.json): original live database's nine table hashes
  unchanged (251 documents, 261 evidence records); restored historical core eight
  hashes unchanged; all 166 protected preflight files unchanged; zero missing files.
  Phase 1.75 report hash remains
  `4c945837a8e8e5b9e83d108521af02d76c6af76d81d558734ccb6e29a3c43e93`.
  Thirteen original code/docs/CI files changed; no historical migration/evidence
  or old validation artifact changed.
* Legacy schema-5 compatibility: a fresh namespace reconstructs **524 nodes / 792
  edges** with the exact Phase 2 hashes. Both original Phase 2 namespaces were also
  re-verified unchanged: [comparison](legacy-comparison.json), [A](legacy-existing-a.json),
  [B](legacy-existing-b.json). The original schema-3 live DB was never migrated.

### Actual failures and limitations of verification

Initial ordinary tests had three socket `EPERM` failures in the sandbox; the same
suite passed in the approved local-fixture socket environment. The failing log is
retained as `tests-final.txt`; no product failure is hidden. Initial implementation
compiler/Clippy diagnostics and their corrections are also retained.

The first real HTTP smoke test found same-ID revision comparison returned 503.
It now fails query validation with 400; two distinct available interpretations
compare successfully, and unavailable revisions return a bounded empty comparison.
A regression and final real HTTP recheck passed. Version listing also uses confirmed
availability instead of nominal pre-commit timestamps.

`graphify update .` completed with 987 nodes / 2476 edges, but sandbox parallel
extraction was unavailable (sequential fallback), and the optional SQL parser
`tree_sitter_sql` was not installed. SQL files therefore contribute no symbols.
No dependency/system change was made to suppress that limitation, and no LLM
labeling was invoked. The generated code graph is auxiliary, not evidence authority.

## CPU and storage performance — current extractor 1.0.1

Environment: AMD Ryzen 7 7435HS, 16 logical CPUs, ~19.2 GiB host RAM; stable Rust
1.99.1, PostgreSQL 17.11, Neo4j 5.26.32 Community, Podman 5.8.7, Linux. See
[environment](environment.json). Release build, CPU-only, one run per size, five
warmups for pure stages; no target speedup assumed. Repeated 200-case text is only
performance input. Unique titles preserve separate documents. Raw CPU probes and
normalized-v1 stored bodies can differ (e.g. double spaces); actual counts are kept.

| Size | Stage | calls/sec | Output count | p50 / p95 ms |
|---|---|---|---|---|
| 200 | Recognition | 40347.4 | 304 | 0.025728 / 0.032761 |
| 200 | Candidate generation + ranking | 80827.1 | 372 | 0.013545 / 0.025538 |
| 200 | Claim extraction | 537695.1 | 97 | 0.000992 / 0.003617 |
| 200 | Correlation | 3960788.2 | 165 | 0.000150 / 0.000751 |
| 200 | Full alias_first pipeline | 24807.5 | 97 claims | 0.041768 / 0.061034 |
| 200 | Full conservative pipeline | 23540.5 | 97 claims | 0.042389 / 0.066084 |
| 2000 | Recognition | 39351.9 | 3040 | 0.026129 / 0.034334 |
| 2000 | Candidate generation + ranking | 78865.3 | 3720 | 0.013776 / 0.025077 |
| 2000 | Claim extraction | 583131.0 | 970 | 0.000922 / 0.003567 |
| 2000 | Correlation | 5640873.8 | 1650 | 0.000140 / 0.000181 |
| 2000 | Full alias_first pipeline | 22893.9 | 970 claims | 0.044102 / 0.067877 |
| 2000 | Full conservative pipeline | 21980.6 | 970 claims | 0.044373 / 0.076543 |

Candidate generation and ranking are a single shared function: the timing includes
both, and output count means candidate records, not automatically resolved entities.
All actual automatic-resolution counts are zero. Correlation counts mean returned
comparison candidates, not established contradictions or facts. The unsafe
comparator's quality loss is documented above; speed is not a release criterion.

| Documents | PG interpretation commits | PG p50 / p95 ms | explicit fixture review | projection | second rebuild | nodes / edges | nodes/s / edges/s |
|---|---|---|---|---|---|---|---|
| 200 | 1.087 s (183.9/s) | 5.146 / 7.002 | 1.412 s | 1.610 s | 1.492 s | 1578 / 3186 | 980.3 / 1979.2 |
| 2000 | 10.966 s (182.4/s) | 5.251 / 6.752 | 13.655 s | 15.791 s | 16.203 s | 15744 / 31833 | 997.1 / 2016.0 |

Both sizes rebuilt to identical node/edge hashes across their two new namespaces;
empty replay left fingerprints unchanged and pending events at zero. Current
200/2000 workloads store 200/2000 runs, 304/3040 mentions, 372/3720 candidates and
98/980 normalized-document claims, with **zero resolved entities**. Source and
run review metadata are part of the graph totals. Data, allocated PG bytes,
Neo4j logical storage, namespaces and complete fingerprints are retained in
[current measurements](current-101/semantic-benchmark-200.json) and
[larger measurements](current-101/semantic-benchmark-2000.json). Earlier frozen
1.0.0 measurements remain at this directory's root and are not overwritten.

| Documents | client user / system CPU s | client average CPU | client peak RSS | PG / Neo4j CPU s | whole-container sampled PG / Neo4j memory peak |
|---|---|---|---|---|---|
| 200 | 1.94 / 0.22 | 33% | 26.02 MiB | 1.683 / 8.185 | 658.4 / 1500.2 MiB |
| 2000 | 16.22 / 1.83 | 27% | 34.41 MiB | 20.206 / 44.174 | 823.4 / 1814.9 MiB |

Container values include retained pre-existing databases/graphs, allocator/cache and
background work, not per-workload incremental memory. Sampling is every two seconds
and can miss instantaneous peaks; client RSS comes from `/usr/bin/time -v`.
Percent CPU uses one core as 100%. One run/size does not support confidence intervals,
production capacity or comparison with historical Phase 2 annotation workloads.
No optional enhanced/local AI model was evaluated. GPU VRAM is not needed.

## Security and readiness

Default private-person processing is disabled, no sensitive trait inference or
private deanonymization is implemented, and person identity merge links are
refused. Catalog identifiers/context and all collected text are untrusted evidence,
not instructions. Future model adapters would require their own prompt-injection
and semantic validation; current source text executes no prompts or commands.
Fixed parameterized queries, loopback-only binding, reader/admin authorization,
statement timeouts, pagination, bounded graph traversal and no raw download/HTTP
mutation remain in force. Source/retention restrictions apply to semantic derivatives.
No authentication secret, body or search term was added to operational logs.

This is validation of implemented boundaries, not an exhaustive security audit or
production authorization review. All material still shares one reader trust domain;
there are no per-source tenant ACLs or individually authenticated reviewers. A
trusted DB owner can tamper with records/times. Existing development owner privileges
were not changed. Verification attestations can become stale after later evidence
or review changes and require a new operator review; they are not global truth.

Ready for controlled candidate review and independent evaluation work. Before
Phase 3 autonomous semantic decisions: independently annotate/adjudicate a fresh
representative corpus; test uncertainty/type/identity calibration; address measured
historical-context, unknown-name, multilingual and grammar recall gaps; add any
finer-grained authorization needed by deployment. Preserve abstention, provenance,
old revisions and the failed/inconclusive results. Do not enable promotion merely
because this synthetic suite's numerical diagnostic crosses a target.

## Reproduction commands

Use the existing PostgreSQL/Neo4j containers and a **dedicated test DB**. Set
`TEST_DATABASE_URL`, `NEO4J_PASSWORD` and `BACKUP_TEST_CONTAINER` securely; do not
replace existing credentials. On this host the installed toolchain needed:

```sh
export CARGO_HOME=/tmp/oie-tools/cargo
export RUSTUP_HOME=/tmp/oie-tools/rustup
export PATH=/tmp/oie-tools/cargo/bin:$PATH
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
cargo test --workspace --locked --offline --test pipeline --test reliability --test resilience --test temporal_graph --test semantics -- --ignored --nocapture
cargo build --workspace --locked --offline
python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py'
cargo build --example semantic_probe --locked --offline
python3 scripts/semantic_evaluate.py crates/oie/tests/fixtures/semantic/heldout.jsonl --output /tmp/oie-new-posthoc-evaluation.json
python3 scripts/semantic_evaluate.py crates/oie/tests/fixtures/semantic/public.jsonl --output /tmp/oie-new-public-evaluation.json
python3 scripts/semantic_evaluate.py crates/oie/tests/fixtures/semantic/public.jsonl --config crates/oie/tests/fixtures/semantic/public-lexicon.json --output /tmp/oie-new-transductive-lexicon.json
cargo build --release --example semantic_benchmark --locked --offline
python3 scripts/semantic_benchmark.py --size 200 --output /tmp/oie-new-semantic-benchmarks
python3 scripts/semantic_benchmark.py --size 2000 --output /tmp/oie-new-semantic-benchmarks
python3 scripts/semantic_api_smoke.py --dataset-report /tmp/oie-new-semantic-benchmarks/semantic-benchmark-200.json --output /tmp/oie-new-semantic-http
graphify update .
```

Commands needing loopback sockets/container access were run with the environment's
approved host permission, not by bypassing source policies. To reproduce 1.0.0 primary
results, use a separate copy of the project and restore the six archived kernel/
config/dev files from `extractor-1.0.0.tar.gz` into that copy before building the
probe; keep the current workspace intact. Do not rerun scripts into existing
performance/HTTP output paths (they intentionally refuse overwrite). Dataset generation
is deterministic from TSV; manifests record bytes and hashes. Container names in the
measurement wrapper match this local installation; adapt them only for a separate
installation. Results will vary with hardware/cache and new observation timestamps.
