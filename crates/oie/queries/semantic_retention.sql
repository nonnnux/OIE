WITH inventory AS (
 SELECT 'semantic_runs'::text AS storage,COUNT(*) AS records,COALESCE(SUM(pg_column_size(o)),0) AS estimated_row_bytes FROM semantic_runs o
 UNION ALL SELECT 'semantic_publications',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_publications o
 UNION ALL SELECT 'semantic_entity_origins',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_entity_origins o
 UNION ALL SELECT 'semantic_objects',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_objects o
 UNION ALL SELECT 'semantic_reviews',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_reviews o
 UNION ALL SELECT 'semantic_resolutions',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_resolutions o
 UNION ALL SELECT 'semantic_identity_reviews',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_identity_reviews o
 UNION ALL SELECT 'semantic_lineage_reviews',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_lineage_reviews o
 UNION ALL SELECT 'semantic_correlations',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_correlations o
 UNION ALL SELECT 'semantic_correlation_reviews',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_correlation_reviews o
 UNION ALL SELECT 'semantic_verifications',COUNT(*),COALESCE(SUM(pg_column_size(o)),0) FROM semantic_verifications o
)
SELECT jsonb_build_object('inventory',(SELECT jsonb_agg(to_jsonb(i)) FROM inventory i),
 'resource','evidence','availability','stored','destructive_execution_enabled',false,
 'source_rights',(SELECT COALESCE(jsonb_object_agg(source_id,redistribution),'{}') FROM source_controls),
 'preservation_active',EXISTS(SELECT 1 FROM preservation_holds WHERE expires_at IS NULL OR expires_at>clock_timestamp()),
 'semantics','Authoritative semantic interpretations and reviews follow evidence preservation. Shared derivatives conservatively inherit all source restrictions/holds; no cleanup or redistribution grant follows this report. Raw/normalized/semantic/graph expiry requires a coordinated reviewed plan.');
