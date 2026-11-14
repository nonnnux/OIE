SELECT jsonb_build_object(
 'semantic_missing_publication_intents',(SELECT COUNT(*) FROM (
  SELECT id FROM semantic_runs UNION ALL SELECT id FROM semantic_reviews UNION ALL SELECT id FROM semantic_resolutions
  UNION ALL SELECT id FROM semantic_identity_reviews UNION ALL SELECT id FROM semantic_lineage_reviews
  UNION ALL SELECT id FROM semantic_correlations UNION ALL SELECT id FROM semantic_correlation_reviews UNION ALL SELECT id FROM semantic_verifications
 ) ids WHERE NOT EXISTS(SELECT 1 FROM semantic_publications p WHERE p.id=ids.id)),
 'semantic_input_reference_errors',(SELECT COUNT(*) FROM semantic_runs s JOIN document_evidence e ON e.id=s.evidence_id WHERE s.document_id<>e.document_id),
 'semantic_missing_objects',(SELECT COUNT(*) FROM semantic_runs s WHERE (SELECT COUNT(*) FROM semantic_objects o WHERE o.run_id=s.id)<>(jsonb_array_length(s.output->'mentions')+jsonb_array_length(s.output->'candidates')+jsonb_array_length(s.output->'claims'))),
 'semantic_claim_reference_errors',(SELECT COUNT(*) FROM semantic_objects o LEFT JOIN semantic_objects s ON s.id=o.subject_id LEFT JOIN semantic_objects t ON t.id=o.object_id WHERE o.kind='claim' AND (s.id IS NULL OR s.kind<>'mention' OR s.run_id<>o.run_id OR (o.object_id IS NOT NULL AND(t.kind<>'mention' OR t.run_id<>o.run_id)))),
 'semantic_candidate_reference_errors',(SELECT COUNT(*) FROM semantic_objects o LEFT JOIN semantic_objects m ON m.id=o.parent_id WHERE o.kind='candidate' AND (m.id IS NULL OR m.kind<>'mention' OR m.run_id<>o.run_id)),
 'semantic_resolution_reference_errors',(SELECT COUNT(*) FROM semantic_resolutions v JOIN semantic_objects m ON m.id=v.mention_id LEFT JOIN semantic_objects c ON c.id=v.candidate_id WHERE m.kind<>'mention' OR(v.candidate_id IS NOT NULL AND(c.kind<>'candidate' OR c.parent_id<>m.id))),
 'semantic_backfill_boundary_errors',(SELECT COUNT(*) FROM semantic_runs s JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE s.available_at<s.recorded_at OR s.available_at<r.finished_at OR s.available_at<e.observed_at),
 'semantic_approved_outbox_missing',(SELECT COUNT(*) FROM semantic_reviews v WHERE v.decision='approved' AND NOT EXISTS(SELECT 1 FROM graph_outbox o WHERE o.kind='semantic' AND o.object_key=v.id))
);
