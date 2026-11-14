SELECT jsonb_build_object(
 'evaluation_sample_reference_errors',(SELECT COUNT(*) FROM evaluation_samples s JOIN document_evidence e ON e.id=s.evidence_id JOIN documents d ON d.id=s.document_id WHERE e.document_id<>s.document_id OR d.content_sha256<>s.content_sha256 OR encode(sha256(convert_to(d.body,'UTF8')),'hex')<>s.body_sha256),
 'evaluation_adjudication_reference_errors',(SELECT COUNT(*) FROM evaluation_adjudications a JOIN evaluation_annotations l ON l.id=a.left_annotation JOIN evaluation_annotations r ON r.id=a.right_annotation WHERE l.sample_id<>a.sample_id OR r.sample_id<>a.sample_id OR l.reviewer_id=r.reviewer_id),
 'discovery_scope_budget_errors',(SELECT COUNT(*) FROM discovery_scopes s WHERE request_count>(policy->>'max_requests')::integer OR job_count>(policy->>'max_jobs')::integer OR request_count<>(SELECT COUNT(*) FROM discovery_requests r JOIN discovery_jobs j ON j.id=r.job_id WHERE j.scope_id=s.id) OR job_count<>(SELECT COUNT(*) FROM discovery_jobs j WHERE j.scope_id=s.id)),
 'discovery_raw_hash_errors',(SELECT COUNT(*) FROM discovery_requests WHERE encode(sha256(body),'hex')<>body_sha256),
 'discovery_export_activation_errors',(SELECT COUNT(*) FROM discovery_exports WHERE jsonb_array_length(disabled_registry->'sources')<>1 OR (disabled_registry->'sources'->0->>'enabled')::boolean OR disabled_registry->'sources'->0->'schedule'<>'null'::jsonb),
 'discovery_missing_request_provenance',(SELECT COUNT(*) FROM discovery_observations o LEFT JOIN discovery_requests r ON r.id=o.request_id WHERE r.id IS NULL)
);
