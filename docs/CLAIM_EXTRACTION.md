# Deterministic claim grammar and correlation

Extractor `oie.deterministic_semantics`, current version **1.0.1**, schema 1, runs
on CPU without AI APIs. 1.0.0 primary results are preserved; 1.0.1's numeric fix was
informed by held-out results and is reported [separately](validation/phase25/POSTHOC.md).

The narrow case-sensitive English grammar requires a recognized subject at the
sentence start, followed by one supported relation and an exact recognized object.
Optional explicit `[id=namespace|value]` markers are retained as evidence separately
from name spans. Supported relation phrases:

| Phrase | Predicate / polarity / modality |
|---|---|
| acquired | acquired / positive / asserted |
| did not acquire; never acquired | acquired / negative / asserted |
| plans to acquire; intends to acquire | acquired / positive / intention, prospective |
| may acquire | acquired / positive / possibility, prospective |
| denied acquiring | acquired / negative / denial |
| is a subsidiary of; was renamed; is located in | subsidiary_of; renamed_to; located_in / positive / asserted |
| links; does not link | links / positive or negative / asserted |

`employed N people [in YYYY]` yields employee_count with an employment context;
`measured N UNIT for CONTEXT in YYYY` yields a measurement. Numeric syntax is
nonnegative decimal, optional correctly grouped commas, <=15 whole digits and
<=6 decimal digits. m/km and g/kg convert through exact bounded integer arithmetic;
people is its own unit. Unknown units retain source values with null conversion;
malformed numbers abstain in 1.0.1. No guessed exchange rates or unit conversions.

Optional trailing `on YYYY-MM-DD` means a supported exact day and half-open daily
validity. `in YYYY` means half-open yearly validity with no invented event instant.
Absent dates remain unknown. Invalid dates/suffixes are not silently discarded.

Attribution wrappers: `According to NAME, ...`, `NAME reported rumors that ...`,
and `NAME said: "..."`. Rumor/quotation plus inner intention/possibility/denial are
preserved in `modality_stack`; attribution points to the exact speaker mention.
Negation stays distinct from denial. A quotation or forecast is never verified
by extracting it. All extracted assertions remain `reported_claim_candidate` and
`verification: unverified`, even after interpretation approval.

Unsupported text abstains. The baseline does not implement general syntax,
coreference, passive voice, synonym semantics, complete multilingual parsing,
implicit dates, nested discourse, sarcasm or arbitrary logical inference. For
example, `was acquired by`, `purchased`, typographic quotation wrappers and
attached Korean particles have measured recall gaps. Exact spans prove where
text came from, not that an interpretation is correct.

## Comparison hypotheses

Comparison requires aligned non-ambiguous candidate identifier hypotheses.
Different predicates with a common subject are related. A contradiction candidate
requires compatible subject/object or converted quantity/context, explicit equal
time scope, opposing polarity or differing compatible values, and asserted,
unattributed, non-prospective claims. Different years, unknown time, incompatible
units/contexts, rumors and intentions do not create contradictions. Object identity
and source independence cannot be inferred from names alone.

The comparator emits equivalent, related, contradiction_candidate, more_specific
or more_general. Source-correction links produce superseded candidates. Separate
lineage reviews distinguish copy_of, independent and retracted declarations;
cycles and independent-copy/same-source assertions are refused. Equivalent claims
with shared reviewed origins become repetition candidates; explicit independence
can produce corroboration_candidate. Otherwise independence is unknown.
Re-running after lineage changes appends a new correlation ID/versioned payload.

Correlation approval requires both interpretations to be currently approved, and
projects candidates with their reviews. It never declares which conflicting claim
is true. Explicit verification procedures are stored separately: uncertain,
disputed, or independently_verified after approved corroboration, current explicit
independence and matching operator-resolved terms. This is an operator attestation
at recording time, not an automated real-world fact oracle. Later source/review
changes require a new attestation; historical attestations are not erased.
