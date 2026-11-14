# Phase 2 measurement protocol

Recorded before the two-size run, 2026-10-29. Synthetic CC0 fixtures only; no
external collection and no intended speedup or throughput gate. Failures remain
reported. A single local run per size is a bounded engineering measurement.

- Sizes: 500 and 5,000 documents, two fixture publishers, one evidence record
  per document, one annotated claim per document. Evenly split source counts.
- Per 20 records: one opposing pair (0/1), one correction pair (2/4), one
  repetition (3 repeats 1). Both assertions remain; a separate disputed review
  links the opposing evidence. 85% of objects share ten hubs; the rest
  are individual targets. About 20% Korean aliases, 10% ambiguous subjects and
  10% unresolved subjects. Names never merge identities. About 10% explicit
  reported event times; other event/validity dates stay null.
- Ingestion uses the HTTP fixture collector and transactional PostgreSQL storage.
  Annotation batches are bounded at 100. Entity creation rate is total new
  resolved entities divided by full annotation wall time (not an isolated insert
  benchmark). All claim/extraction semantics are hand-authored synthetic input.
- Project to a new UUID namespace in bounded batches, compare expected and actual
  ID/payload fingerprints. Reconstruct again into a different namespace. Compare
  counts and fingerprints. Replay the first target and require no duplicates.
  Measure projection/reconstruction separately from fingerprint verification.
- Read queries: five untimed warmups, then 100 sequential samples for temporal
  claim filtering, evidence lookup, and bounded three-hop neighborhoods. Report
  nearest-rank p50/p95 and min/max, not a confidence interval. No parallel-load
  or universal graph-completeness claim. Traversals can be truncated by bounds.
- Record schema allocated size and relation breakdown before/after graph metadata,
  plus Neo4j logical payload bytes and whole-database disk deltas collected by the
  runner. Disk deltas include indexes, transaction logs and allocation effects;
  they are not per-record physical size. Do not run unrelated tests during these
  measurements. Preserve all schemas, namespaces and negative measurements.
- `/usr/bin/time -v` measures client user/system CPU, elapsed time and peak RSS.
  Podman snapshots record database/container memory, CPU and disk before/after;
  sampled memory is not a server peak. Shared laptop, fixed existing Compose
  Neo4j heap/page-cache budgets, warm caches allowed. Record runtime versions.

Outage/crash/concurrency checks are separate correctness tests, not latency samples.

Pre-final inspection amendment: the initial two retained runs generated eight hubs
and 85% hub references because paired corrections reuse their original object.
Final runs in `final/` use all ten hubs and the same 85%/15% split. They also
recompute stored Neo4j payload hashes during verification. Preliminary artifacts
remain available; final measurements, rather than the preliminary ones, are used
in REPORT.md. No performance acceptance threshold was introduced after measurement.
