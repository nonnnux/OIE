WITH inventory AS (
 SELECT 'raw'::text AS resource,f.id::text AS id,ARRAY[r.source_id] AS source_ids,f.received_at AS last_at,octet_length(f.body)::bigint AS bytes,
 CASE WHEN f.error_code='response_unobserved' THEN 'unobserved' WHEN f.body_complete THEN 'complete' ELSE 'partial' END AS availability
 FROM fetches f JOIN ingestion_runs r ON r.id=f.run_id
 UNION ALL SELECT 'document',d.id::text,COALESCE(array_agg(DISTINCT r.source_id) FILTER(WHERE r.source_id IS NOT NULL),'{}'),COALESCE(MAX(e.observed_at),d.first_ingested_at),pg_column_size(to_jsonb(d))::bigint,'stored'
 FROM documents d LEFT JOIN document_evidence e ON e.document_id=d.id LEFT JOIN fetches f ON f.id=e.fetch_id LEFT JOIN ingestion_runs r ON r.id=f.run_id GROUP BY d.id
 UNION ALL SELECT 'source',s.id,ARRAY[s.id],s.updated_at,pg_column_size(to_jsonb(s))::bigint,'stored' FROM sources s
 UNION ALL SELECT 'revision',v.id::text,ARRAY[v.source_id],v.recorded_at,pg_column_size(to_jsonb(v))::bigint,'stored' FROM source_revisions v
 UNION ALL SELECT 'evidence',e.id::text,ARRAY[r.source_id],e.observed_at,pg_column_size(to_jsonb(e))::bigint,'stored' FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id
 UNION ALL SELECT 'observation','run:'||r.id::text,ARRAY[r.source_id],COALESCE(r.finished_at,r.started_at),pg_column_size(to_jsonb(r))::bigint,'stored' FROM ingestion_runs r
 UNION ALL SELECT 'observation','fetch:'||f.id::text,ARRAY[r.source_id],f.received_at,pg_column_size(ROW(f.id,f.run_id,f.requested_url,f.requested_at,f.received_at,f.status,f.response_headers,f.body_sha256,f.body_complete,f.error_code))::bigint,'stored' FROM fetches f JOIN ingestion_runs r ON r.id=f.run_id
 UNION ALL SELECT 'log',a.id::text,ARRAY[]::text[],a.occurred_at,pg_column_size(to_jsonb(a))::bigint,'stored' FROM audit_events a
), evaluated AS (
 SELECT i.*,p.keep_days,p.expirable,
 EXISTS(SELECT 1 FROM preservation_holds h WHERE (h.expires_at IS NULL OR h.expires_at>clock_timestamp()) AND (h.source_id IS NULL OR h.source_id=ANY(i.source_ids))) AS held,
 COALESCE((SELECT jsonb_object_agg(c.source_id,c.redistribution) FROM source_controls c WHERE c.source_id=ANY(i.source_ids)),'{}') AS redistribution
 FROM inventory i CROSS JOIN LATERAL (
   SELECT bool_and(rr.keep_days IS NOT NULL) AS expirable,MAX(rr.keep_days) AS keep_days
   FROM unnest(CASE WHEN cardinality(i.source_ids)=0 THEN ARRAY[NULL::text] ELSE i.source_ids END) s(id)
   LEFT JOIN source_controls c ON c.source_id=s.id
   JOIN retention_rules rr ON rr.class=COALESCE(c.retention_class,CASE WHEN s.id IS NULL THEN 'standard' ELSE 'preserve' END) AND rr.resource=i.resource
 ) p
), states AS (
 SELECT *,CASE WHEN held THEN 'held' WHEN expirable AND last_at+keep_days*interval '1 day'<=clock_timestamp() THEN 'eligible_for_review' ELSE 'retained' END AS lifecycle FROM evaluated
)
SELECT jsonb_build_object(
 'as_of',clock_timestamp(),'destructive_execution_enabled',false,
 'resources',COALESCE((SELECT jsonb_agg(to_jsonb(x) ORDER BY resource,lifecycle) FROM (SELECT resource,lifecycle,COUNT(*) AS records,SUM(bytes) AS estimated_logical_bytes FROM states GROUP BY resource,lifecycle) x),'[]'),
 'preview',COALESCE((SELECT jsonb_agg(to_jsonb(x)) FROM (SELECT resource,id,source_ids,lifecycle,availability,keep_days,bytes,redistribution FROM states WHERE lifecycle<>'retained' ORDER BY resource,id LIMIT 100) x),'[]'),
 'policies',(SELECT jsonb_agg(to_jsonb(p) ORDER BY class,resource) FROM retention_rules p),
 'active_holds',(SELECT COUNT(*) FROM preservation_holds WHERE expires_at IS NULL OR expires_at>clock_timestamp()),
 'physical_database_bytes',pg_database_size(current_database()),
 'notes',jsonb_build_array('Simulation only; no deletion or automatic expiry execution.','Logical payload/row estimates are not allocated disk bytes.','Future payload removal must retain identifiers, hashes, temporal metadata and provenance tombstones; referenced metadata needs a reviewed dependency plan.','Storage availability and redistribution permission are independent.','Operational logs cover audit_events; stderr/journal retention is operator-managed.','Graph policy is represented; no graph records exist before Phase 2.')
);
