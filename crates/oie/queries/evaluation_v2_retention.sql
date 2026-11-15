SELECT jsonb_build_object(
 'sealed_datasets',(SELECT COUNT(*) FROM evaluation_datasets_v2),
 'dataset_items',(SELECT COUNT(*) FROM evaluation_dataset_items_v2),
 'all_attributions',(SELECT COUNT(*) FROM evaluation_attributions_v2),
 'replays',(SELECT COUNT(*) FROM evaluation_replays_v2),
 'attempts',(SELECT COUNT(*) FROM evaluation_replay_attempts_v2),
 'events',(SELECT COUNT(*) FROM evaluation_replay_events_v2),
 'results',(SELECT COUNT(*) FROM evaluation_replay_results_v2),
 'snapshot_text_bytes',(SELECT COALESCE(SUM(octet_length(canonical_manifest)),0) FROM evaluation_datasets_v2),
 'preservation_active',EXISTS(SELECT 1 FROM preservation_holds WHERE expires_at IS NULL OR expires_at>clock_timestamp()),
 'destructive_execution_enabled',false,
 'policy','Preserve all v2 snapshots, exclusions, attributions, attempts, errors and conflicting outputs. Apply all attributed source restrictions/holds. No cleanup executor or public material endpoint.'
);
