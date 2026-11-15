//! Content-addressed, immutable population sealing. No collection or truth inference.
use crate::normalize::sha256;
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

pub const DATASET_SCHEMA_VERSION: u32 = 2;
pub const SELECTION_ALGORITHM: &str = "oie.body_group_sha256_order";
pub const SELECTION_VERSION: &str = "1";
pub const REPRESENTATION_VERSION: &str = "oie.stored_normalized_v1";
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Partition {
    Development,
    Calibration,
    Heldout,
    Excluded,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetOrigin {
    Synthetic,
    PreservedPublic,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attribution {
    pub evidence_id: Uuid,
    pub source_id: String,
    pub source_revision_id: Uuid,
    pub raw_response_sha256: String,
    pub access_review_reference: String,
    pub domain: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PopulationDocument {
    pub document_id: Uuid,
    pub title: String,
    pub body: String,
    pub normalization_version: u32,
    pub content_sha256: String,
    pub attributions: Vec<Attribution>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Population {
    pub snapshot_reference: String,
    pub captured_at: DateTime<Utc>,
    pub origin: DatasetOrigin,
    pub declared_document_count: u64,
    pub complete: bool,
    pub documents: Vec<PopulationDocument>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FamilyReference {
    pub family: String,
    pub review_reference: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriorUse {
    pub reference: String,
    pub partition: Partition,
    pub document_id: Option<Uuid>,
    pub body_sha256: Option<String>,
    pub source_family: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NearDuplicateCandidate {
    pub left: Uuid,
    pub right: Uuid,
    pub basis_reference: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealPolicy {
    pub dataset_id: String,
    pub seed: String,
    pub population_limit: usize,
    pub selection_limit: usize,
    pub source_partitions: BTreeMap<String, Partition>,
    pub source_families: BTreeMap<String, FamilyReference>,
    pub prior_inventory_review: Option<String>,
    pub prior_uses: Vec<PriorUse>,
    pub near_duplicate_candidates: Vec<NearDuplicateCandidate>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    Confirmed,
    Suspected,
    Unchecked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeakageKind {
    SameDocument,
    SameNormalizedBody,
    SourceFamilyOverlap,
    PartitionConflict,
    PriorUse,
    NearDuplicateCandidate,
    NearDuplicateUnassessed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeakageFinding {
    pub kind: LeakageKind,
    pub certainty: Certainty,
    pub related_documents: Vec<Uuid>,
    pub reference: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    UnknownAttribution,
    PartitionConflict,
    SourceFamilyConflict,
    PriorUse,
    PriorInventoryUnreviewed,
    FamilyUnreviewed,
    DuplicateBody,
    NearDuplicateReview,
    ExplicitExclusion,
    SelectionLimit,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetItem {
    pub document: PopulationDocument,
    pub primary_evidence_id: Uuid,
    pub partition: Partition,
    pub duplicate_group: String,
    pub findings: Vec<LeakageFinding>,
    pub exclusion_reasons: Vec<ExclusionReason>,
    pub near_duplicate_review_pending: bool,
}
impl DatasetItem {
    pub fn selected(&self) -> bool {
        self.exclusion_reasons.is_empty() && self.partition != Partition::Excluded
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionCounts {
    pub population: u64,
    pub selected: u64,
    pub excluded: u64,
    pub exclusion_reasons: BTreeMap<ExclusionReason, u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestPayload {
    schema_version: u32,
    dataset_id: String,
    revision: String,
    snapshot_reference: String,
    captured_at: DateTime<Utc>,
    origin: DatasetOrigin,
    population_sha256: String,
    algorithm: String,
    algorithm_version: String,
    representation_version: String,
    policy: SealPolicy,
    items: Vec<DatasetItem>,
    counts: SelectionCounts,
}
/// Private fields, no mutation API. Deserialized manifests must pass verify().
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetManifestV2 {
    payload: ManifestPayload,
    manifest_hash: String,
}
impl DatasetManifestV2 {
    pub fn manifest_hash(&self) -> &str {
        &self.manifest_hash
    }
    pub fn revision(&self) -> &str {
        &self.payload.revision
    }
    pub fn dataset_id(&self) -> &str {
        &self.payload.dataset_id
    }
    pub fn items(&self) -> &[DatasetItem] {
        &self.payload.items
    }
    pub fn selected(&self) -> impl Iterator<Item = &DatasetItem> {
        self.items().iter().filter(|i| i.selected())
    }
    pub fn counts(&self) -> &SelectionCounts {
        &self.payload.counts
    }
    pub fn origin(&self) -> DatasetOrigin {
        self.payload.origin
    }
    pub fn policy(&self) -> &SealPolicy {
        &self.payload.policy
    }
    pub fn near_duplicate_review_pending(&self) -> bool {
        !self.items().is_empty()
    }
    pub fn verify(&self) -> Result<()> {
        let reconstructed = seal(
            Population {
                snapshot_reference: self.payload.snapshot_reference.clone(),
                captured_at: self.payload.captured_at,
                origin: self.payload.origin,
                declared_document_count: self.items().len() as u64,
                complete: true,
                documents: self.items().iter().map(|i| i.document.clone()).collect(),
            },
            self.payload.policy.clone(),
        )?;
        ensure!(
            serde_json::to_vec(self)? == serde_json::to_vec(&reconstructed)?,
            "dataset seal mismatch"
        );
        Ok(())
    }
}
pub fn clean(value: &str) -> String {
    value
        .nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn content_hash(title: &str, body: &str) -> Result<String> {
    Ok(sha256(&serde_json::to_vec(&(1, title, body))?))
}
pub fn body_hash(body: &str) -> String {
    sha256(clean(body).as_bytes())
}
pub(crate) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(sha256(&serde_json::to_vec(value)?))
}
pub(crate) fn metadata(value: &str, max: usize) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control),
        "invalid bounded metadata"
    );
    Ok(())
}
pub(crate) fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn finding(
    kind: LeakageKind,
    certainty: Certainty,
    related_documents: Vec<Uuid>,
    reference: Option<String>,
) -> LeakageFinding {
    LeakageFinding {
        kind,
        certainty,
        related_documents,
        reference,
    }
}
fn exclude(item: &mut DatasetItem, reason: ExclusionReason) {
    if !item.exclusion_reasons.contains(&reason) {
        item.exclusion_reasons.push(reason);
    }
}

pub fn seal(mut population: Population, mut policy: SealPolicy) -> Result<DatasetManifestV2> {
    metadata(&policy.dataset_id, 128)?;
    metadata(&policy.seed, 128)?;
    metadata(&population.snapshot_reference, 512)?;
    ensure!(
        population.complete
            && population.declared_document_count == population.documents.len() as u64,
        "incomplete or truncated population"
    );
    ensure!(
        (1..=10000).contains(&policy.population_limit)
            && policy.selection_limit <= policy.population_limit
            && population.documents.len() <= policy.population_limit,
        "population exceeds explicit cap"
    );
    ensure!(
        policy.prior_uses.len() <= 100000
            && policy.near_duplicate_candidates.len() <= 10000
            && policy.source_partitions.len() <= 1024
            && policy.source_families.len() <= 1024,
        "policy exceeds bounds"
    );
    for source in policy.source_partitions.keys() {
        metadata(source, 96)?;
    }
    for (source, f) in &policy.source_families {
        metadata(source, 96)?;
        metadata(&f.family, 256)?;
        metadata(&f.review_reference, 2000)?;
    }
    if let Some(r) = &policy.prior_inventory_review {
        metadata(r, 2000)?;
    }
    let mut ids = BTreeSet::new();
    let mut evidence = BTreeSet::new();
    let mut bytes = 0usize;
    for d in &mut population.documents {
        ensure!(
            !d.document_id.is_nil() && ids.insert(d.document_id),
            "duplicate/invalid population document"
        );
        bytes = bytes
            .checked_add(d.title.len() + d.body.len())
            .ok_or_else(|| anyhow::anyhow!("population bytes overflow"))?;
        ensure!(
            d.title.len() + d.body.len() <= 1024 * 1024 && bytes <= 64 * 1024 * 1024,
            "population text budget exceeded; no truncation permitted"
        );
        ensure!(
            d.normalization_version == 1
                && clean(&d.title) == d.title
                && clean(&d.body) == d.body
                && !d.title.contains('\0')
                && !d.body.contains('\0')
                && (!d.title.is_empty() || !d.body.is_empty()),
            "unsupported stored representation"
        );
        ensure!(
            d.content_sha256 == content_hash(&d.title, &d.body)?,
            "document content hash mismatch"
        );
        ensure!(
            !d.attributions.is_empty() && d.attributions.len() <= 1024,
            "all known evidence attributions required within explicit cap"
        );
        for a in &d.attributions {
            ensure!(
                !a.evidence_id.is_nil()
                    && !a.source_revision_id.is_nil()
                    && evidence.insert(a.evidence_id)
                    && is_hash(&a.raw_response_sha256),
                "invalid/duplicate evidence reference"
            );
            metadata(&a.source_id, 96)?;
            metadata(&a.access_review_reference, 2000)?;
            if let Some(domain) = &a.domain {
                metadata(domain, 256)?;
            }
        }
        d.attributions
            .sort_by(|a, b| (&a.source_id, a.evidence_id).cmp(&(&b.source_id, b.evidence_id)));
    }
    population.documents.sort_by_key(|d| d.document_id);
    for prior in &policy.prior_uses {
        metadata(&prior.reference, 512)?;
        ensure!(
            prior.document_id.is_some()
                || prior.body_sha256.is_some()
                || prior.source_family.is_some(),
            "empty prior-use key"
        );
        if let Some(h) = &prior.body_sha256 {
            ensure!(is_hash(h), "invalid prior body hash");
        }
        if let Some(f) = &prior.source_family {
            metadata(f, 256)?;
        }
    }
    policy
        .prior_uses
        .sort_by_cached_key(|p| serde_json::to_string(p).unwrap_or_default());
    for c in &mut policy.near_duplicate_candidates {
        ensure!(
            c.left != c.right && ids.contains(&c.left) && ids.contains(&c.right),
            "unknown near-duplicate reference"
        );
        metadata(&c.basis_reference, 2000)?;
        if c.left > c.right {
            std::mem::swap(&mut c.left, &mut c.right);
        }
    }
    policy.near_duplicate_candidates.sort_by(|a, b| {
        (a.left, a.right, &a.basis_reference).cmp(&(b.left, b.right, &b.basis_reference))
    });
    let population_sha256 = digest(&population)?;
    let revision = digest(&(DATASET_SCHEMA_VERSION, &population_sha256, &policy))?;
    let mut items = vec![];
    for d in &population.documents {
        let partitions = d
            .attributions
            .iter()
            .filter_map(|a| policy.source_partitions.get(&a.source_id).copied())
            .collect::<BTreeSet<_>>();
        let mut item = DatasetItem {
            document: d.clone(),
            primary_evidence_id: d.attributions[0].evidence_id,
            partition: partitions
                .iter()
                .next()
                .copied()
                .unwrap_or(Partition::Excluded),
            duplicate_group: body_hash(&d.body),
            findings: vec![finding(
                LeakageKind::NearDuplicateUnassessed,
                Certainty::Unchecked,
                vec![],
                None,
            )],
            exclusion_reasons: vec![],
            near_duplicate_review_pending: true,
        };
        if d.attributions
            .iter()
            .any(|a| !policy.source_partitions.contains_key(&a.source_id))
        {
            exclude(&mut item, ExclusionReason::UnknownAttribution);
        }
        if partitions.len() != 1 {
            exclude(&mut item, ExclusionReason::PartitionConflict);
            item.findings.push(finding(
                LeakageKind::PartitionConflict,
                Certainty::Confirmed,
                vec![d.document_id],
                None,
            ));
        }
        if partitions.contains(&Partition::Excluded) {
            exclude(&mut item, ExclusionReason::ExplicitExclusion);
        }
        if partitions.contains(&Partition::Heldout) {
            if policy.prior_inventory_review.is_none() {
                exclude(&mut item, ExclusionReason::PriorInventoryUnreviewed);
            }
            if d.attributions
                .iter()
                .any(|a| !policy.source_families.contains_key(&a.source_id))
            {
                exclude(&mut item, ExclusionReason::FamilyUnreviewed);
            }
        }
        for prior in &policy.prior_uses {
            let same_document = prior.document_id == Some(d.document_id);
            let same_body = prior.body_sha256.as_ref() == Some(&item.duplicate_group);
            let same_family = prior.source_family.as_ref().is_some_and(|f| {
                d.attributions.iter().any(|a| {
                    policy
                        .source_families
                        .get(&a.source_id)
                        .is_some_and(|v| &v.family == f)
                })
            });
            if same_document
                || same_body
                || (same_family && partitions.iter().any(|p| *p != prior.partition))
            {
                exclude(&mut item, ExclusionReason::PriorUse);
                item.findings.push(finding(
                    if same_document {
                        LeakageKind::SameDocument
                    } else if same_body {
                        LeakageKind::SameNormalizedBody
                    } else {
                        LeakageKind::SourceFamilyOverlap
                    },
                    Certainty::Confirmed,
                    vec![],
                    Some(prior.reference.clone()),
                ));
                item.findings.push(finding(
                    LeakageKind::PriorUse,
                    Certainty::Confirmed,
                    vec![],
                    Some(prior.reference.clone()),
                ));
            }
        }
        items.push(item);
    }
    let mut bodies: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut families: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        bodies
            .entry(item.duplicate_group.clone())
            .or_default()
            .push(i);
        for a in &item.document.attributions {
            if let Some(f) = policy.source_families.get(&a.source_id) {
                families.entry(f.family.clone()).or_default().push(i);
            }
        }
    }
    for indexes in bodies.values() {
        if indexes.len() < 2 {
            continue;
        }
        let related = indexes
            .iter()
            .map(|i| items[*i].document.document_id)
            .collect::<Vec<_>>();
        let partitions = indexes
            .iter()
            .map(|i| items[*i].partition)
            .collect::<BTreeSet<_>>();
        for i in indexes {
            items[*i].findings.push(finding(
                LeakageKind::SameNormalizedBody,
                Certainty::Confirmed,
                related.clone(),
                None,
            ));
            if partitions.len() > 1 {
                exclude(&mut items[*i], ExclusionReason::PartitionConflict);
            }
        }
        let mut eligible = indexes
            .iter()
            .copied()
            .filter(|i| items[*i].selected())
            .collect::<Vec<_>>();
        eligible.sort_by_key(|i| {
            digest(&(&policy.seed, items[*i].document.document_id)).unwrap_or_default()
        });
        for i in eligible.into_iter().skip(1) {
            exclude(&mut items[i], ExclusionReason::DuplicateBody);
        }
    }
    for (family, indexes) in families {
        let partitions = indexes
            .iter()
            .map(|i| items[*i].partition)
            .collect::<BTreeSet<_>>();
        if partitions.len() > 1 {
            let related = indexes
                .iter()
                .map(|i| items[*i].document.document_id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            for i in indexes {
                exclude(&mut items[i], ExclusionReason::SourceFamilyConflict);
                items[i].findings.push(finding(
                    LeakageKind::SourceFamilyOverlap,
                    Certainty::Confirmed,
                    related.clone(),
                    Some(family.clone()),
                ));
            }
        }
    }
    for c in &policy.near_duplicate_candidates {
        for item in &mut items {
            if [c.left, c.right].contains(&item.document.document_id) {
                exclude(item, ExclusionReason::NearDuplicateReview);
                item.findings.push(finding(
                    LeakageKind::NearDuplicateCandidate,
                    Certainty::Suspected,
                    vec![c.left, c.right],
                    Some(c.basis_reference.clone()),
                ));
            }
        }
    }
    let mut selected = items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.selected())
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    selected.sort_by_key(|i| {
        digest(&(
            &policy.seed,
            &items[*i].duplicate_group,
            items[*i].document.document_id,
        ))
        .unwrap_or_default()
    });
    for i in selected.into_iter().skip(policy.selection_limit) {
        exclude(&mut items[i], ExclusionReason::SelectionLimit);
    }
    for item in &mut items {
        item.exclusion_reasons.sort();
        item.findings
            .sort_by_cached_key(|f| serde_json::to_string(f).unwrap_or_default());
        item.findings
            .dedup_by(|a, b| serde_json::to_string(a).ok() == serde_json::to_string(b).ok());
    }
    let selected = items.iter().filter(|i| i.selected()).count() as u64;
    let mut reasons = BTreeMap::new();
    for item in &items {
        for reason in &item.exclusion_reasons {
            *reasons.entry(*reason).or_default() += 1;
        }
    }
    let payload = ManifestPayload {
        schema_version: DATASET_SCHEMA_VERSION,
        dataset_id: policy.dataset_id.clone(),
        revision,
        snapshot_reference: population.snapshot_reference,
        captured_at: population.captured_at,
        origin: population.origin,
        population_sha256,
        algorithm: SELECTION_ALGORITHM.into(),
        algorithm_version: SELECTION_VERSION.into(),
        representation_version: REPRESENTATION_VERSION.into(),
        policy,
        counts: SelectionCounts {
            population: items.len() as u64,
            selected,
            excluded: items.len() as u64 - selected,
            exclusion_reasons: reasons,
        },
        items,
    };
    Ok(DatasetManifestV2 {
        manifest_hash: digest(&payload)?,
        payload,
    })
}
