# Phase 2.5 protocol — recorded before implementation/evaluation

2026-10-30, Asia/Seoul. Preserve original Phase 0–2 sources, migrations, evidence,
validation reports and graph namespaces. Test only fresh isolated schemas and
namespaces. No LLM/GPU/commercial service or new dependency is required.

Implement exact evidence spans over normalized-v1 document fields, versioned
interpretations, conservative catalog candidate generation, narrowly specified
claim syntax, explicit modality/attribution, and temporal/unit-aware correlation
candidates. Every interpretation is a candidate until a recorded operator review;
review approves an interpretation, not truth. No automatic physical entity merge.
Reviewed identity links can be reversed without changing original mention IDs.

Quality gates fixed in advance:

1. Complete evidence traceability and correct attribution on the deterministic
   acceptance suite; zero false identity merges on a fixed critical regression set.
2. At least 95% precision for automatically promoted links on an adequately sized,
   independent test set. Report attempted/abstained links and all denominators.
   An empty promotion set is not a passed precision gate. Use at least 100 attempted
   links and a 95% Wilson lower bound at least .95 as an additional conservative
   numerical gate; independent provenance is a separate necessary condition.
3. Engineer/assistant-authored synthetic labels, authored public-text annotations
   and independently human-verified gold are different categories. Never relabel
   an assistant annotation as human verification. Without independent gold,
   promotion stays disabled and overall broad semantic validation is INCONCLUSIVE.
4. Define development cases before freezing rule code. Freeze extractor/config
   hashes before authoring/running held-out cases. Aim for >=200 individually
   specified cases spanning homonyms, aliases, historical names, ambiguity,
   abstention, polarity, modality, attribution, units, time and source dependence.
   Do not count workload repetitions as independent gold cases.
5. Preserve primary failures. Any rule adjustment informed by held-out results is
   post-hoc, versioned and reported separately; it does not turn that set into an
   independent generalization test. Report per-subsystem counts and errors. Fixed
   corpus scores are descriptive; statistical intervals do not establish open-world
   accuracy, label correctness or independent sampling.

Performance protocol: CPU-only deterministic workloads at 200 and 2,000 document
interpretations (repetitions are performance input only), plus >=100 samples for
candidate-generation and correlation latency. Report recognition/resolution/claim
rates together with output counts/quality, semantic PG write time, projection and
second-namespace replay time, duplicate-free replay, CPU and client peak RSS.
Use existing DBs/containers with fresh schema/namespace isolation. Record hardware,
versions, hashes and all limits; no throughput/speedup target is presumed.

Final checks: fmt, strict all-target Clippy, workspace tests/build, existing DB/
process/backup/graph suites, semantic adversarial/transaction/temporal/API tests,
actual loopback HTTP, projection crash-window/outage/rebuild tests, historical
fingerprints and graphify update. Report unavailable checks explicitly.
