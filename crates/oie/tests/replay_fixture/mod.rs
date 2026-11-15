use oie::{
    evaluation::{dataset::*, replay::*},
    normalize::sha256,
    semantic::Config,
};
use std::collections::BTreeMap;
use uuid::Uuid;
pub fn document(id: u128, title: &str, body: &str, source: &str) -> PopulationDocument {
    PopulationDocument {
        document_id: Uuid::from_u128(id),
        title: title.into(),
        body: body.into(),
        normalization_version: 1,
        content_sha256: content_hash(title, body).unwrap(),
        attributions: vec![Attribution {
            evidence_id: Uuid::from_u128(id + 100),
            source_id: source.into(),
            source_revision_id: Uuid::from_u128(id + 200),
            raw_response_sha256: sha256(b"synthetic response"),
            access_review_reference: "CC0 fixture dated 2026-11-15".into(),
            domain: Some("synthetic".into()),
        }],
    }
}
pub fn population(documents: Vec<PopulationDocument>) -> Population {
    Population {
        snapshot_reference: "synthetic-complete-snapshot-1".into(),
        captured_at: "2026-11-15T00:00:00Z".parse().unwrap(),
        origin: DatasetOrigin::Synthetic,
        declared_document_count: documents.len() as u64,
        complete: true,
        documents,
    }
}
pub fn policy() -> SealPolicy {
    SealPolicy {
        dataset_id: "local-engineering-fixture".into(),
        seed: "fixed-seed".into(),
        population_limit: 100,
        selection_limit: 100,
        source_partitions: BTreeMap::from([
            ("a".into(), Partition::Development),
            ("b".into(), Partition::Heldout),
        ]),
        source_families: BTreeMap::from([
            (
                "a".into(),
                FamilyReference {
                    family: "family-a".into(),
                    review_reference: "fixture assignment".into(),
                },
            ),
            (
                "b".into(),
                FamilyReference {
                    family: "family-b".into(),
                    review_reference: "fixture assignment".into(),
                },
            ),
        ]),
        prior_inventory_review: Some("all local fixture history listed".into()),
        prior_uses: vec![],
        near_duplicate_candidates: vec![],
    }
}
pub fn dataset() -> DatasetManifestV2 {
    seal(
        population(vec![
            document(1, "one", "Atlas acquired Beryl in 2024.", "a"),
            document(
                2,
                "two",
                "Juniper Institute purchased Cedar Foundation in 2024.",
                "b",
            ),
        ]),
        policy(),
    )
    .unwrap()
}
pub fn config() -> Config {
    serde_json::from_str(include_str!("../../../../config/semantics.example.json")).unwrap()
}
pub fn definition(m: &DatasetManifestV2, extractor: Extractor) -> ReplayDefinition {
    ReplayDefinition::new(m, extractor, config(), "nonrandom-fixture".into(), 1).unwrap()
}
