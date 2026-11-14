-- Read-only validation metadata; intentionally excludes raw/normalized content.
SELECT jsonb_pretty(jsonb_build_object(
  'observed_at', clock_timestamp(),
  'migrations', (SELECT jsonb_agg(version ORDER BY version) FROM _sqlx_migrations WHERE success),
  'runs', (SELECT jsonb_agg(to_jsonb(x)) FROM (
    SELECT id,source_id,source_revision_id,trigger,state,started_at,finished_at,
      documents_seen,documents_inserted,documents_seen-documents_inserted AS duplicate_observations,error_code
    FROM ingestion_runs ORDER BY started_at
  ) x),
  'fetches', (SELECT jsonb_agg(to_jsonb(x)) FROM (
    SELECT r.source_id,f.purpose,f.status,f.reserved_at,f.requested_at,f.received_at,
      octet_length(f.body) AS bytes,f.body_sha256,f.body_complete,f.error_code,f.remote_addr
    FROM fetches f JOIN ingestion_runs r ON r.id=f.run_id ORDER BY f.requested_at
  ) x),
  'counts', jsonb_build_object(
    'documents', (SELECT COUNT(*) FROM documents),
    'evidence', (SELECT COUNT(*) FROM document_evidence),
    'fetches', (SELECT COUNT(*) FROM fetches),
    'usgs_reported_publication_values', (
      SELECT COUNT(*) FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id
      JOIN ingestion_runs r ON r.id=f.run_id
      WHERE r.source_id='usgs-earthquakes-day' AND e.reported_published_at IS NOT NULL
    ),
    'armed_schedules', (SELECT COUNT(*) FROM source_state WHERE scheduled)
  )
));
