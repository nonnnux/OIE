# Conservative identity candidates

The baseline is a small reviewed catalog, not open-world NER. Categories are data,
not a hardcoded ontology: the example covers organization, government institution,
company, location, event, product, technology and named project. Persons are disabled
by default. Enabling publicly relevant persons requires a catalog public-person
flag and an explicit necessity/permission review; private deanonymization and
sensitive-trait inference have no implementation.

Recognition preserves exact title/body spans in UTF-8 bytes, longest non-overlapping
aliases, punctuation and source case. Normalized text is NFC lowercase. Language is
a Hangul/Kana/catalog hint or `und`, not a calibrated language classifier. The
normalization-v1 ingestion layer already canonicalizes document whitespace/Unicode;
offsets refer to those stored fields, not positions inside the original HTTP bytes.
Unsupported tokenization (including attached Korean particles) can miss mentions.

Candidate generation matches catalog aliases. The conservative ordinal ranking
uses a matching explicit `[id=namespace|value]` span, whole-word context keywords,
reviewed source context and explicit claim-event compatibility with historical
aliases. Conflicting codes and out-of-interval aliases are rejected. Ties preserve
ambiguity; weak alias-only evidence requires review. Unknown historical event time
does not establish historical identity. Scores are ordinal signals, never
probabilities or fabricated confidence. Context keywords can be misleading and
negated; candidate proposals are not resolved identities.

Identifier namespaces follow the existing resolver. `fixture` is accepted only for
loopback synthetic evidence. Public catalogs must supply an allowed explicit
identifier assertion; URL syntax is not proof of its real-world ownership.
Recognition-only entries may have `identifier: null`; their local lexicon hash is
not an external identity, they always require review and cannot resolve without
a new catalog interpretation containing a real reviewed identifier.

| Decision | Meaning |
|---|---|
| candidate | Multi-signal ranked proposal, still unresolved |
| ambiguous | Several equally supported hypotheses |
| requires_review | Insufficient evidence, person restriction or recognition-only entry |
| rejected | Explicit conflict / incompatible historical alias |
| resolved | Separately recorded operator identifier assertion with selected candidate and basis |

Automatic resolved-identity promotion is **hardcoded off**. The [evaluation gate](EVALUATION.md)
requires independent adequately sized labels, >=95% precision, nonzero reported
coverage and a separate zero-false-merge critical regression. Assistant-authored
cases do not satisfy the independence requirement, regardless of their scores.

`semantic-review` records immutable resolution versions and rejects stale
predecessors. A rejected candidate requires a new interpretation before resolution.
An explicit identity review links two existing entities with evidence and a basis;
`undo` appends a reversal. Neither changes the entity IDs nor destroys original
mentions. Person entities cannot participate in these cross-entity merge links.
Subsidiary and rename claims remain claims, not identity equality. Active pair links
are not a transitive physical union or automatically selected canonical entity.

The offline `alias_first` comparator deliberately guesses a first alias candidate;
it is evaluation-only and never records operational decisions. Compare its coverage,
wrong links and contradiction errors with the conservative baseline. Higher recall
does not make name-only guessing safe.
