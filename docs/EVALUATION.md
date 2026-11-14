# Semantic evaluation, scope and reproduction

The [pre-implementation protocol](validation/phase25/PROTOCOL.md) fixes quality gates
and preservation. The [report](validation/phase25/REPORT.md) links actual commands,
counts, failures, resources and hashes. Do not infer open-world semantic accuracy
from this small deterministic catalog and authored grammar suite.

## Data and independence

`crates/oie/tests/fixtures/semantic/` contains 24 development, **200 individually
specified held-out synthetic cases**, and eight public-text cases. Each synthetic
case is a separately authored literal TSV row, not a generated parameter sweep or
performance repetition. Cases share catalog entities and linguistic motifs and
are **not independently sampled observations**. The 40 paired comparisons are
part of the 200 cases, not 40 additional independent cases.

TSV columns: ID, family, annotated text, claim labels, comparison text, expected
relation, critical-suite membership. `[[text~category~identity-or-?]]` marks exact
gold mentions. Claim labels reference annotated mention indices; literal values,
units, conversions, polarity, modality nesting, attribution and time are specified
separately from extractor output. `semantic_dataset.py` only compiles this notation
to JSONL and byte offsets; it does not query the extractor. Missing categories,
passives, synonyms, Korean clauses and other understandable unsupported claims
have positive gold labels, so abstention incurs recall loss. Default-excluded
person mentions are intentionally not person-recognition targets.

All current labels are **assistant-authored annotations, not independently
human-verified gold**. No label has been relabeled as a human review. Development
metrics were inspected before the rule/config hash freeze. The 200 held-out rows
were authored and run afterward; the same assistant authored both implementation
and cases, so this separation prevents direct test tuning but does not establish
independent generalization. Independent expert annotation/adjudication is missing.

`extractor-freeze.json` fixes the 1.0.0 kernel/config/development hashes;
`extractor-1.0.0.tar.gz` and `freeze-verification.json` preserve matching source.
Primary results remain `heldout-primary-metrics.json`; a counter-accounting
correction and numerical Wilson diagnostic are in `heldout-primary-recount.json`
(same measured rates). The malformed-number fix changed the version to 1.0.1;
`heldout-posthoc-101-final.json` is explicitly **post-hoc**, not a replacement
independent test. See [change record](validation/phase25/POSTHOC.md).

Eight frozen USGS GeoJSON place summaries were read from existing Phase 1.5 evidence,
not newly collected. Each retains actual source/document/evidence IDs, content/raw
response hashes, observation/publication dates and original URLs. Credit: U.S.
Geological Survey. USGS-produced information is in the U.S. public domain; third-party
material is excepted under the [official copyright policy](https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits),
reviewed 2026-10-30. These fixtures use only short textual place summaries, no media,
logos or people. Place-subspan annotations do not fabricate identity identifiers.

The frozen synthetic catalog recognizes **0/8** public names. A separately provided
recognition-only lexicon recognizes **8/8**, with zero link attempts; it is explicitly
a **transductive lexicon demonstration built from those annotations**, not a
held-out NER result. Real-text metrics are separate, not pooled into the synthetic
score. Public identity/claim accuracy is inconclusive because there are no adjudicated
identity/claim labels. Source license does not validate annotation correctness.

Synthetic text, catalog and annotation fixtures are CC0-1.0. Code is MIT; USGS
material keeps its own provenance/rights. No private-person data or real-world
person linking appears in the dataset. Do not reuse any current set as independent
gold after tuning on its errors; create another independently reviewed partition.

## Accounting

`semantic_probe` runs the typed Rust recognizer, ranker, claim parser and comparator.
`semantic_evaluate.py` compares predictions with independent fixture labels. Its
small unittest suite checks Unicode byte offsets, empty-output undefined precision,
and wrong-link FP+FN accounting. All ratios include numerator/denominator; empty
precision is null, never 100%.

* Spans: exact field-byte boundaries; micro P/R/F1. Category metrics compare each
  proposed category separately, penalizing extra ambiguous types.
* Linking: a unique `candidate`-state proposal is an attempted link hypothesis.
  Wrong proposals count as FP and missed correct links as FN; abstentions include
  unrecognized gold mentions. Conditional accuracy uses all attempted proposals.
  There are no actual automatic promotions. Pairwise false merge/split compares
  known labeled identities among attempted links; unknown identities are excluded.
  It is a dependent diagnostic, not the operational physical-merge rate. Unlinked
  gold links/abstentions are reported separately to prevent a zero-output pass.
* Claims: exact subject/predicate/object-or-literal, polarity, modality stack,
  attribution, time scope and complete evidence boundaries. Components use all
  gold claims as denominator, missing claims score zero. Alignment prefers equal
  subject span then order. Evidence grounding additionally verifies every predicted
  quote against exact input bytes; grounding does not imply semantic correctness.
* Contradictions: first claim on each paired input; positive class is
  contradiction_candidate, no binary truth. False rate uses gold negatives;
  missed rate uses gold positives. Full relation-class accuracy is also reported.
* Temporal: separate actual PG acceptance probes for knowledge cutoffs, explicit
  event filters, backfill exclusion and revision reconstruction. These are fixed
  deterministic checks, not estimated population accuracies.

No population confidence interval is statistically justified for this dependent,
assistant-authored corpus. The numerical Wilson lower bound is shown only as the
pre-specified **conditional IID diagnostic** for the promotion gate; independence
and annotation correctness are separate unmet requirements. No rank is a probability.

## Release gate

Automatic resolved links require >=95% precision on an adequately sized independent
test, >=100 attempts and a Wilson lower bound >=.95, plus zero false merges on a
fixed critical suite. Coverage/abstention must be disclosed. Primary conservative
proposals score 153/155 precision, 153/286 recall, 166/321 abstention. The 45-case
critical suite has 20 proposals across 48 mentions, zero wrong proposals, and zero
actual promotions/physical merges. The independent-gold requirement is unmet:
**automatic promotion stays disabled; broad semantic validation is INCONCLUSIVE**.

The deterministic development acceptance set has 15/15 exact claims and grounded
evidence, including all three attributed claims. This bounded acceptance result
does not erase the held-out omissions or expand the supported grammar.

## Commands and performance

```sh
cargo build --locked --example semantic_probe
python3 scripts/semantic_dataset.py development
python3 scripts/semantic_dataset.py heldout
python3 -m unittest discover -s scripts -p 'test_semantic_evaluation.py'
python3 scripts/semantic_evaluate.py crates/oie/tests/fixtures/semantic/development.jsonl --output /tmp/oie-dev-metrics.json
python3 scripts/semantic_evaluate.py crates/oie/tests/fixtures/semantic/heldout.jsonl --output /tmp/oie-current-posthoc-metrics.json
python3 scripts/semantic_evaluate.py crates/oie/tests/fixtures/semantic/public.jsonl --output /tmp/oie-public-metrics.json
cargo build --release --locked --example semantic_benchmark
python3 scripts/semantic_benchmark.py --size 200 --output /tmp/oie-semantic-perf-new
python3 scripts/semantic_benchmark.py --size 2000 --output /tmp/oie-semantic-perf-new
```

Set dedicated `TEST_DATABASE_URL` and local `NEO4J_PASSWORD` for performance tests.
The runner creates and retains new schemas and two UUID namespaces, never deletes
an existing graph. Release-mode workloads repeat fixed CC0 text with unique titles;
2000 repetitions are not additional quality samples. Raw-input CPU probes and
normalized-v1 PostgreSQL inputs can yield different counts (whitespace is canonicalized
on ingestion); both counts are retained rather than forced equal.

Measurements cover recognition, combined candidate generation/ranking (the shared
resolution function), claim extraction, complete conservative/unsafe-alias pipelines,
correlation, PG commits, explicit fixture review, projection and second-namespace
rebuild/empty replay. p50/p95 use nearest-rank per-call samples after five CPU warmups;
PG samples include transaction/confirmation time without synthetic warmup. Memory
and CPU are measured with `/usr/bin/time -v` plus container cgroup counters. Container
memory includes pre-existing retained graphs/cache/allocator state, not incremental
per-workload RAM. A single run per size does not estimate latency uncertainty,
production load capacity or cross-hardware speedups. No optional AI model was run.
