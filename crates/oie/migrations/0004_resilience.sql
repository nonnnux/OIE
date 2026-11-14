CREATE TABLE retention_rules (
    class TEXT NOT NULL CHECK (class IN ('preserve','standard','short_lived')),
    resource TEXT NOT NULL CHECK (resource IN ('raw','document','source','revision','evidence','observation','log','graph')),
    keep_days INTEGER CHECK (keep_days BETWEEN 0 AND 36500),
    PRIMARY KEY(class,resource)
);
INSERT INTO retention_rules(class,resource,keep_days)
SELECT class,resource,CASE
    WHEN class='preserve' THEN NULL
    WHEN resource IN ('source','revision','evidence') THEN NULL
    WHEN class='standard' AND resource='raw' THEN 90
    WHEN class='standard' AND resource='log' THEN 90
    WHEN class='short_lived' AND resource='raw' THEN 7
    WHEN class='short_lived' THEN 30
    ELSE NULL END
FROM unnest(ARRAY['preserve','standard','short_lived']) class,
     unnest(ARRAY['raw','document','source','revision','evidence','observation','log','graph']) resource;

CREATE TABLE source_controls (
    source_id TEXT PRIMARY KEY REFERENCES sources(id),
    retention_class TEXT NOT NULL DEFAULT 'preserve' CHECK (retention_class IN ('preserve','standard','short_lived')),
    redistribution TEXT NOT NULL DEFAULT 'unknown' CHECK (redistribution IN ('unknown','allowed','restricted')),
    review_note TEXT NOT NULL DEFAULT 'No redistribution decision recorded; storage availability is not permission.',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
INSERT INTO source_controls(source_id) SELECT id FROM sources;

CREATE TABLE preservation_holds (
    id UUID PRIMARY KEY,
    source_id TEXT REFERENCES sources(id),
    reason TEXT NOT NULL CHECK (length(reason) BETWEEN 1 AND 2000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ,
    created_by TEXT NOT NULL DEFAULT current_user,
    CHECK (expires_at IS NULL OR expires_at>created_at)
);

CREATE TABLE audit_events (
    id UUID PRIMARY KEY,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    details JSONB NOT NULL DEFAULT '{}'
);
CREATE INDEX audit_events_time_idx ON audit_events(occurred_at);
-- There is intentionally no deletion executor, expiry trigger, or cascading delete.
