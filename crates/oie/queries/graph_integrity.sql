SELECT jsonb_build_object(
 'outbox_payload_hash_mismatch',(SELECT COUNT(*) FROM graph_outbox WHERE payload_sha256<>encode(sha256(convert_to(payload::text,'UTF8')),'hex')),
 'missing_revision_outbox',(SELECT COUNT(*) FROM source_revisions v WHERE NOT EXISTS(SELECT 1 FROM graph_outbox o WHERE o.kind='revision' AND o.object_key=v.id::text)),
 'missing_observation_outbox',(SELECT COUNT(*) FROM fetches f WHERE f.error_code IS DISTINCT FROM 'response_unobserved' AND NOT EXISTS(SELECT 1 FROM graph_outbox o WHERE o.kind='observation' AND o.object_key=f.id::text)),
 'missing_evidence_outbox',(SELECT COUNT(*) FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE r.state='succeeded' AND NOT EXISTS(SELECT 1 FROM graph_outbox o WHERE o.kind='evidence' AND o.object_key=e.id::text)),
 'missing_claim_outbox',(SELECT COUNT(*) FROM knowledge_claims c WHERE NOT EXISTS(SELECT 1 FROM graph_outbox o WHERE o.kind='claim' AND o.object_key=c.id)),
 'claim_without_attributed_evidence',(SELECT COUNT(*) FROM knowledge_claims c WHERE NOT EXISTS(SELECT 1 FROM knowledge_support s JOIN document_evidence e ON e.id=s.evidence_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE s.claim_id=c.id AND s.stance='supports' AND r.source_id=c.source_id)),
 'invalid_review_evidence',(SELECT COUNT(*) FROM knowledge_reviews v CROSS JOIN LATERAL jsonb_array_elements_text(v.evidence_ids) ref(id) WHERE NOT EXISTS(SELECT 1 FROM document_evidence e WHERE e.id=ref.id::uuid)),
 'invalid_resolution',(SELECT COUNT(*) FROM knowledge_mentions WHERE (resolution_state='identifier_assertion')<>(entity_id IS NOT NULL)),
 'missing_temporal_fields',(SELECT COUNT(*) FROM knowledge_claims WHERE recorded_at IS NULL OR (valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_from>=valid_to)),
 'invalid_projection_lease',(SELECT COUNT(*) FROM projection_targets WHERE (active_token IS NULL)<>(lease_until IS NULL)),
 'orphan_projection_receipts',(SELECT COUNT(*) FROM projection_receipts r LEFT JOIN graph_outbox o ON o.id=r.outbox_id LEFT JOIN projection_targets t ON t.namespace=r.namespace WHERE o.id IS NULL OR t.namespace IS NULL)
);
