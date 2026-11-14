# Access and security boundaries

The HTTP API remains **loopback-only**. Non-loopback binds fail before connecting
to PostgreSQL, even when tokens are configured. It is not a production identity
service, tenant authorization system or internet-facing deployment.

| Boundary | Access |
|---|---|
| `/healthz` | Public DB health only |
| `/sources` without a token | Source ID/name/category only; no URLs, review text or material |
| Documents and graph material | Valid reader or admin bearer token |
| Operational metrics, integrity, retention and projection health | Admin bearer token |
| Raw response bytes | No HTTP endpoint, including for admins |
| Migrations, backup/restore, policy/hold changes, knowledge imports | Local CLI and its database/OS authorization; no public mutation API |

Set `OIE_READER_TOKEN` and `OIE_ADMIN_TOKEN` through the operator's secure service
environment. Unset tokens deny the corresponding role. Empty, short, non-ASCII,
whitespace-containing or identical role tokens reject startup; tokens must be
32–512 non-whitespace ASCII characters. Choose unpredictable values. The code
does not create, persist, rotate or print production credentials. Do not commit
tokens, DB passwords or private backup artifacts. Test credentials are randomly
generated for the lifetime of a controlled test process.

Send `Authorization: Bearer ...`; duplicate/invalid authorization headers fail
closed. Admin includes reader access; reader cannot read operational metrics or
apply policy. The public surface is explicitly allowlisted; newly added routes
default to requiring reader access. Existing document response shapes/pagination
remain compatible for authenticated clients. This intentionally changes the old
unauthenticated material-access behavior.

Token digests are compared without early byte exits. There are no cookies, login
redirects or raw downloads. Authorized material/operational reads append a bounded
route/role audit record before execution; inability to audit yields 503. Denials
are logged as route/method/status, without tokens, query strings, source bodies
or credentials. Role audit is not individual human identity attribution.

All material is a single reader trust domain in this phase. There are no per-user,
per-source tenant grants. Public clients cannot traverse graphs or read evidence;
graph routes must use the same reader boundary and hydrate authorized evidence
from PostgreSQL. A source's technical availability does not grant redistribution
permission. Put separately authorized populations in separate deployments until
an explicit finer-grained policy is implemented.

## Database privileges

Phase 2.5 material routes inherit this same reader boundary. Semantic extraction,
review, correlation and publication are local DB-authorized CLI operations; there
is no HTTP mutation, SQL or Cypher execution endpoint. Administrative JSON and
extractor output are bounded and validated against immutable evidence spans.
All extraction output remains a candidate. Persons are disabled by default;
enabling explicitly public persons requires a necessity/permission basis and still
never automatically promotes them. Cross-entity person merge links are refused.
Recognition-only lexicon IDs cannot masquerade as external identity assertions.

No model executes collected text, so prompt-like source strings have no command or
instruction authority. A future model adapter would need isolation and its own
prompt-injection evaluation; evidence-span validation alone is insufficient.
Catalog context words and operator attestations are fallible, not truth oracles.
Queries use fixed parameterized SQL and bounds; roles, source bodies, query strings
and credentials are not logged. Synthetic evaluation output files intentionally
contain authored fixtures; public evaluation files contain only credited USGS
place summaries and provenance, no person annotations or newly collected profiles.

Semantic derivatives inherit preservation holds and source restrictions; there is
no automatic deletion or redistribution grant. Backup includes interpretation,
decision and post-commit publication tables. API histories use confirmed knowledge
availability, not source publication dates. A trusted database owner remains able
to alter records, clocks and review bases. Least-privilege deployment and individual
reviewer attribution remain operator responsibilities; no existing login grants or
credentials are modified by this change.

Existing login credentials/roles are not modified automatically. The checked-in
[role template](sql/roles.sql) separates read access, raw ingestion, operator and
future projection duties. It is for review, not an automatically executed
migration. Applying it to an existing installation or attaching logins requires
operator approval. A deterministic integration test creates a new NOLOGIN reader
role inside a rolled-back test transaction and verifies actual SQL denial of raw
body reads and evidence updates. No existing role is altered by that experiment.

The current Compose owner is a development administrative role. Before production,
use separate migration/operator and service logins, apply reviewed grants and test
them against the deployment. API tokens do not make an overprivileged DB login
least-privileged. Restore intentionally omits original ownership/ACLs; assign
reviewed destination roles independently.

## Continuing defenses and limits

Source HTTP uses bounded bodies/timeouts, checked DNS addresses pinned per attempt,
no redirects/proxies, persistent origin budgets, robots checks and Retry-After.
Source restrictions remain effective independently of API authentication. Text,
XML and JSON remain untrusted data, never executable instructions. SQL is bound;
graph queries are fixed/parameterized with no public Cypher. Namespaces are checked
against PostgreSQL ownership before traversal. Immutable graph payload conflicts
or missing endpoints abort the Neo4j transaction. Projection verification recomputes
payload hashes instead of trusting stored hash properties.

Neo4j is local-only and uses environment credentials. Bounded traversal depth,
fanout, result/body sizes and client timeouts reduce accidental expansion. The
tested Neo4j 5.26 Query API has no per-query server deadline option, so a client
timeout does not prove server work stopped. Deploy explicit server query/resource
policies before hostile or concurrent public load. Names and quotes remain
restricted material even though raw document bodies are not mirrored into Neo4j.

Tokens travel over local HTTP; TLS, rotation/issuance, revocation, external identity,
network egress enforcement, WORM storage and tamper protection against DB owners
are not supplied. An OS user/DB administrator remains trusted. Do not expose the
development service through an unreviewed proxy/tunnel. Private archives need
operator-managed encryption, storage permissions, rights review and backup access.
