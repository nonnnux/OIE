WITH runs AS (
 SELECT source_id, COUNT(*) AS attempts,
 COUNT(*) FILTER(WHERE state='succeeded') AS succeeded,
 COUNT(*) FILTER(WHERE state='failed') AS failed,
 COUNT(*) FILTER(WHERE state='running') AS running,
 COUNT(*) FILTER(WHERE trigger='scheduled') AS scheduled_attempts,
 COALESCE(SUM(documents_seen) FILTER(WHERE state='succeeded'),0) AS documents_seen,
 COALESCE(SUM(documents_inserted) FILTER(WHERE state='succeeded'),0) AS new_unique_documents,
 COALESCE(SUM(documents_seen-documents_inserted) FILTER(WHERE state='succeeded'),0) AS duplicate_observations,
 MAX(finished_at) FILTER(WHERE state='succeeded') AS last_success_at,
 AVG(EXTRACT(EPOCH FROM finished_at-started_at)*1000) FILTER(WHERE state<>'running') AS mean_collection_latency_ms,
 MAX(EXTRACT(EPOCH FROM finished_at-started_at)*1000) FILTER(WHERE state<>'running') AS max_collection_latency_ms
 FROM ingestion_runs GROUP BY source_id
), failure_counts AS (
 SELECT source_id,error_code,COUNT(*) AS n FROM ingestion_runs WHERE state='failed' GROUP BY source_id,error_code
), failures AS (
 SELECT source_id,jsonb_object_agg(error_code,n) AS categories FROM failure_counts GROUP BY source_id
), fetch_counts AS (
 SELECT r.source_id,COUNT(*) AS recorded_fetch_attempts,
 COUNT(*) FILTER(WHERE f.status IS NOT NULL) AS observed_http_responses,
 COUNT(*) FILTER(WHERE f.purpose='content' AND f.status BETWEEN 200 AND 299) AS successful_content_responses,
 COUNT(*) FILTER(WHERE f.error_code='response_unobserved') AS response_unobserved,
 COUNT(*) FILTER(WHERE NOT f.body_complete) AS incomplete_responses
 FROM fetches f JOIN ingestion_runs r ON r.id=f.run_id GROUP BY r.source_id
), retry_groups AS (
 SELECT r.source_id,f.run_id,f.purpose,GREATEST(COUNT(*)-1,0) AS retries FROM fetches f JOIN ingestion_runs r ON r.id=f.run_id GROUP BY r.source_id,f.run_id,f.purpose
), retries AS (SELECT source_id,SUM(retries) AS request_retries FROM retry_groups GROUP BY source_id),
 observations AS (
 SELECT r.source_id,COUNT(*) AS evidence_records,MAX(e.observed_at) AS last_document_observed_at,
 MAX(e.reported_published_at) AS latest_reported_publication_at
 FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id GROUP BY r.source_id
), first_observations AS (
 SELECT DISTINCT ON(r.source_id,e.document_id) r.source_id,e.document_id,e.observed_at,e.reported_published_at
 FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id
 ORDER BY r.source_id,e.document_id,e.observed_at,e.id
), delays AS (
 SELECT source_id,COUNT(*) FILTER(WHERE reported_published_at IS NOT NULL) AS publication_delay_samples,
 COUNT(*) FILTER(WHERE reported_published_at>observed_at) AS future_publication_samples,
 AVG(EXTRACT(EPOCH FROM observed_at-reported_published_at)) FILTER(WHERE reported_published_at<=observed_at) AS mean_publication_to_first_observation_secs
 FROM first_observations GROUP BY source_id
), per_source AS (
 SELECT s.id AS source_id,s.config->>'url' AS url,COALESCE(s.config->>'category','uncategorized') AS category,
 st.enabled,st.scheduled,st.interval_secs,st.next_due_at,st.retry_attempt,st.failure_streak,st.active_run_id,st.lease_until,
 NULLIF(s.config->'schedule'->>'freshness_secs','')::bigint AS freshness_expectation_secs,
 COALESCE(r.attempts,0) AS attempts,COALESCE(r.succeeded,0) AS succeeded,COALESCE(r.failed,0) AS failed,COALESCE(r.running,0) AS running,
 COALESCE(r.scheduled_attempts,0) AS scheduled_attempts,COALESCE(r.documents_seen,0) AS documents_seen,
 COALESCE(r.new_unique_documents,0) AS new_unique_documents,COALESCE(r.duplicate_observations,0) AS duplicate_observations,
 r.last_success_at,EXTRACT(EPOCH FROM clock_timestamp()-r.last_success_at) AS seconds_since_last_success,
 r.mean_collection_latency_ms,r.max_collection_latency_ms,COALESCE(failures.categories,'{}') AS failure_categories,
 COALESCE(f.recorded_fetch_attempts,0) AS recorded_fetch_attempts,COALESCE(f.observed_http_responses,0) AS observed_http_responses,
 COALESCE(f.successful_content_responses,0) AS successful_content_responses,COALESCE(f.response_unobserved,0) AS response_unobserved,
 COALESCE(f.incomplete_responses,0) AS incomplete_responses,COALESCE(retries.request_retries,0) AS request_retries,
 COALESCE(o.evidence_records,0) AS evidence_records,o.last_document_observed_at,o.latest_reported_publication_at,
 COALESCE(d.publication_delay_samples,0) AS publication_delay_samples,COALESCE(d.future_publication_samples,0) AS future_publication_samples,
 d.mean_publication_to_first_observation_secs,
 r.last_success_at IS NULL AS never_succeeded,o.last_document_observed_at IS NULL AS missing_data,
 CASE WHEN NOT st.enabled THEN 'disabled' WHEN r.last_success_at IS NULL THEN 'never_succeeded'
 WHEN s.config->'schedule'->>'freshness_secs' IS NULL THEN 'unconfigured'
 WHEN clock_timestamp()-r.last_success_at>(s.config->'schedule'->>'freshness_secs')::bigint*interval '1 second' THEN 'stale' ELSE 'fresh' END AS collection_freshness
 FROM sources s JOIN source_state st ON st.source_id=s.id LEFT JOIN runs r ON r.source_id=s.id
 LEFT JOIN failures ON failures.source_id=s.id LEFT JOIN fetch_counts f ON f.source_id=s.id
 LEFT JOIN retries ON retries.source_id=s.id LEFT JOIN observations o ON o.source_id=s.id LEFT JOIN delays d ON d.source_id=s.id
)
SELECT jsonb_build_object('as_of',clock_timestamp(),'sources',COALESCE((SELECT jsonb_agg(to_jsonb(p) ORDER BY source_id) FROM per_source p),'[]'),
 'storage',jsonb_build_object('documents',(SELECT COUNT(*) FROM documents),'evidence',(SELECT COUNT(*) FROM document_evidence),'raw_body_bytes',(SELECT COALESCE(SUM(octet_length(body)),0) FROM fetches)),
 'origin_budgets',COALESCE((SELECT jsonb_agg(to_jsonb(b) ORDER BY origin) FROM origin_budgets b),'[]'))
