//! CPU-only synthetic replay measurement. Never opens a DB or collects a source.
use anyhow::{Result, ensure};
use oie::{
    evaluation::{dataset::*, replay::*},
    normalize::sha256,
    semantic::Config,
};
use serde_json::json;
use std::{collections::BTreeMap, time::Instant};
use uuid::Uuid;
fn peak_rss() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| {
            line.strip_prefix("VmHWM:")
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse::<u64>().ok())
                .map(|kb| kb * 1024)
        })
}
fn main() -> Result<()> {
    let n = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "24".into())
        .parse::<usize>()?;
    ensure!((1..=1000).contains(&n), "fixture size must be 1..1000");
    let mut documents = vec![];
    for index in 0..n {
        let text = if index % 2 == 0 {
            "Atlas acquired Beryl in 2024."
        } else {
            "Juniper Institute purchased Cedar Foundation in 2024."
        };
        let body = format!("{text} Replay fixture sequence {index}.");
        let title = format!("sealed replay fixture {index}");
        documents.push(PopulationDocument {
            document_id: Uuid::from_u128(index as u128 + 1),
            content_sha256: content_hash(&title, &body)?,
            title,
            body: body.clone(),
            normalization_version: 1,
            attributions: vec![Attribution {
                evidence_id: Uuid::from_u128(index as u128 + 10001),
                source_id: if index % 2 == 0 { "a" } else { "b" }.into(),
                source_revision_id: Uuid::from_u128(index as u128 + 20001),
                raw_response_sha256: sha256(body.as_bytes()),
                access_review_reference:
                    "Authored CC0 local synthetic payload, fixture review 2026-11-15".into(),
                domain: Some("synthetic engineering fixture".into()),
            }],
        });
    }
    let policy=SealPolicy {dataset_id:"m30b-cpu-engineering-fixture".into(),seed:"fixed-seal-v1".into(),population_limit:n,selection_limit:n,
        source_partitions:BTreeMap::from([("a".into(),Partition::Development),("b".into(),Partition::Heldout)]),
        source_families:BTreeMap::from([("a".into(),FamilyReference{family:"synthetic-a".into(),review_reference:"authored fixture assignment".into()}),("b".into(),FamilyReference{family:"synthetic-b".into(),review_reference:"authored fixture assignment".into()})]),
        prior_inventory_review:Some("Explicit local synthetic universe; three historical fixture inventories included, external universes unasserted".into()),
        prior_uses:oie::evaluation::replay_store::historical_fixture_uses()?,near_duplicate_candidates:vec![]};
    let manifest = seal(
        Population {
            snapshot_reference: format!("complete-authored-fixture-{n}"),
            captured_at: "2026-11-15T00:00:00Z".parse()?,
            origin: DatasetOrigin::Synthetic,
            declared_document_count: n as u64,
            complete: true,
            documents,
        },
        policy,
    )?;
    let config: Config =
        serde_json::from_str(include_str!("../../../config/semantics.example.json"))?;
    let mut reports = vec![];
    for extractor in [Extractor::Baseline, Extractor::General] {
        let definition = ReplayDefinition::new(
            &manifest,
            extractor,
            config.clone(),
            "deterministic-no-rng".into(),
            1,
        )?;
        let mut manifest_validation_ns = vec![];
        let mut definition_validation_ns = vec![];
        for _ in 0..5 {
            let start = Instant::now();
            manifest.verify()?;
            manifest_validation_ns.push(start.elapsed().as_nanos());
            let start = Instant::now();
            definition.validate(&manifest)?;
            definition_validation_ns.push(start.elapsed().as_nanos());
        }
        let mut outputs = vec![];
        let mut timings = vec![];
        let started = Instant::now();
        for item in manifest.selected() {
            let begin = Instant::now();
            let output = execute_item(&manifest, &definition, item.document.document_id)?;
            timings.push(Timing {
                document_id: item.document.document_id,
                elapsed_ns: u64::try_from(begin.elapsed().as_nanos())?,
                peak_rss_bytes: peak_rss(),
            });
            outputs.push(output);
        }
        let elapsed_wall_ns = started.elapsed().as_nanos();
        let context_start = Instant::now();
        let prepared = PreparedReplay::new(&manifest, &definition)?;
        let prepared_context_ns = context_start.elapsed().as_nanos();
        let mut conflicts = 0;
        let mut prepared_outputs = vec![];
        let mut prepared_timings = vec![];
        let prepared_start = Instant::now();
        for old in &outputs {
            let start = Instant::now();
            let repeated = prepared.execute(old.document_id)?;
            prepared_timings.push(Timing {
                document_id: old.document_id,
                elapsed_ns: u64::try_from(start.elapsed().as_nanos())?,
                peak_rss_bytes: peak_rss(),
            });
            if check_commit(Some(old), &repeated).is_err() {
                conflicts += 1;
            }
            prepared_outputs.push(repeated);
        }
        let prepared_wall_ns = prepared_start.elapsed().as_nanos();
        let mut prepared_summary =
            summarize(&manifest, &definition, &prepared_outputs, &prepared_timings)?;
        prepared_summary.reproducibility = Some(conflicts == 0);
        prepared_summary.output_conflicts = Some(conflicts);
        prepared_summary.integration_status = "NOT_RUN_CPU_FIXTURE_ONLY".into();
        let mut report = summarize(&manifest, &definition, &outputs, &timings)?;
        report.reproducibility = Some(conflicts == 0);
        report.output_conflicts = Some(conflicts);
        report.integration_status = "NOT_RUN_CPU_FIXTURE_ONLY".into();
        reports.push(json!({"identity":definition.identity(),"summary":report,"measured_wall_ns_first_pass":elapsed_wall_ns,"prepared_summary":prepared_summary,"prepared_context_ns":prepared_context_ns,"prepared_wall_ns":prepared_wall_ns,"validation_profile":{"manifest_verify_samples_ns":manifest_validation_ns,"definition_validate_including_seal_samples_ns":definition_validation_ns},"output_fingerprints":outputs.iter().map(|o|json!({"document_id":o.document_id,"sha256":o.output_sha256,"prepared_sha256":prepared_outputs.iter().find(|r|r.document_id==o.document_id).map(|r|&r.output_sha256)})).collect::<Vec<_>>()}));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"scope":"authored synthetic CPU engineering replay; no independent gold or DB durability evidence","manifest_sha256":manifest.manifest_hash(),"revision":manifest.revision(),"selection_counts":manifest.counts(),"memory_definition":"Linux process VmHWM; cumulative process peak, not per-extractor incremental memory","build_profile":if cfg!(debug_assertions){"debug"}else{"release"},"reports":reports})
        )?
    );
    ensure!(
        reports
            .iter()
            .all(|r| r["summary"]["output_conflicts"] == 0),
        "prepared replay output fingerprint conflict"
    );
    Ok(())
}
