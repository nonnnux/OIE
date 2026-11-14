SELECT jsonb_build_object(
 'evaluation_samples',(SELECT COUNT(*) FROM evaluation_samples),
 'evaluation_annotations',(SELECT COUNT(*) FROM evaluation_annotations),
 'evaluation_predictions',(SELECT COUNT(*) FROM evaluation_predictions),
 'discovery_candidates',(SELECT COUNT(*) FROM discovery_candidates),
 'discovery_observations',(SELECT COUNT(*) FROM discovery_observations),
 'quarantined_response_bytes',(SELECT COALESCE(SUM(octet_length(body)),0) FROM discovery_requests),
 'preservation_active',EXISTS(SELECT 1 FROM preservation_holds WHERE expires_at IS NULL OR expires_at>clock_timestamp()),
 'destructive_execution_enabled',false,
 'semantics','Research derivatives remain restricted evidence. Discovery inspection permission is not a redistribution grant. Corpus rights and source restrictions/holds apply. No automatic cleanup, activation, profiling or graph promotion.'
);
