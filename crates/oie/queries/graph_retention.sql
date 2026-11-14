WITH inventory AS (
 SELECT 'graph'::text AS resource,'graph_outbox'::text AS storage,COUNT(*) AS records,COALESCE(SUM(pg_column_size(o)),0) AS estimated_logical_bytes,MAX(recorded_at) AS last_at FROM graph_outbox o
 UNION ALL SELECT 'graph','projection_manifest',COUNT(*),COALESCE(SUM(pg_column_size(o)),0),NULL FROM projection_objects o
 UNION ALL SELECT 'evidence','knowledge_claims',COUNT(*),COALESCE(SUM(pg_column_size(o)),0),MAX(recorded_at) FROM knowledge_claims o
 UNION ALL SELECT 'evidence','knowledge_mentions',COUNT(*),COALESCE(SUM(pg_column_size(o)),0),MAX(recorded_at) FROM knowledge_mentions o
 UNION ALL SELECT 'evidence','knowledge_entities',COUNT(*),COALESCE(SUM(pg_column_size(o)),0),MAX(recorded_at) FROM knowledge_entities o
 UNION ALL SELECT 'evidence','knowledge_support',COUNT(*),COALESCE(SUM(pg_column_size(o)),0),MAX(recorded_at) FROM knowledge_support o
 UNION ALL SELECT 'evidence','knowledge_reviews',COUNT(*),COALESCE(SUM(pg_column_size(o)),0),MAX(recorded_at) FROM knowledge_reviews o
 UNION ALL SELECT 'evidence','knowledge_events',COUNT(*),COALESCE(SUM(pg_column_size(o)),0),MAX(recorded_at) FROM knowledge_events o
), policies AS (
 SELECT r.resource,bool_and(r.keep_days IS NOT NULL) AS expirable,MAX(r.keep_days) AS keep_days
 FROM source_controls c JOIN retention_rules r ON r.class=c.retention_class GROUP BY r.resource
)
SELECT jsonb_build_object('inventory',(SELECT jsonb_agg(to_jsonb(i)||jsonb_build_object('keep_days',p.keep_days,'lifecycle',CASE WHEN EXISTS(SELECT 1 FROM preservation_holds WHERE expires_at IS NULL OR expires_at>clock_timestamp()) THEN 'held' WHEN p.expirable AND i.last_at+p.keep_days*interval '1 day'<=clock_timestamp() THEN 'eligible_for_review' ELSE 'retained' END)) FROM inventory i LEFT JOIN policies p USING(resource)),
 'redistribution',(SELECT COALESCE(jsonb_object_agg(source_id,redistribution),'{}') FROM source_controls),
 'semantics','Conservative whole-projection simulation: longest/all source policies and any active hold protect shared graph/annotations; no deletion. Authoritative annotations use evidence retention. Neo4j allocated bytes are measured separately by the operator.');
