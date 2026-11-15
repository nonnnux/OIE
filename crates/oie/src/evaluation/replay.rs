//! Frozen CPU extractor replay, explicit adapter deferral and raw-count reporting.
use super::{dataset::*, protocol_v2::*, scoring};
use crate::{
    semantic::{self, Config, Interpretation, SemanticExtractor},
    semantic_general::{self, GeneralExtractor, Mode},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    sync::OnceLock,
};
use uuid::Uuid;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Extractor {
    Baseline,
    General,
}
impl Extractor {
    pub fn identity(self) -> (&'static str, &'static str) {
        match self {
            Self::Baseline => (semantic::EXTRACTOR_ID, semantic::EXTRACTOR_VERSION),
            Self::General => (semantic_general::METHOD, semantic_general::VERSION),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayIdentity {
    pub manifest_sha256: String,
    pub extractor: Extractor,
    pub extractor_name: String,
    pub extractor_version: String,
    pub binary_sha256: String,
    pub source_sha256: String,
    pub config_sha256: String,
    pub representation_version: String,
    pub seed: String,
    pub concurrency: u16,
    pub adapter_version: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayDefinition {
    identity: ReplayIdentity,
    config: Config,
    id: String,
}
fn binary_hash() -> Result<String> {
    static HASH: OnceLock<String> = OnceLock::new();
    if let Some(h) = HASH.get() {
        return Ok(h.clone());
    }
    let mut file = std::fs::File::open(std::env::current_exe()?)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let value = format!("{:x}", hash.finalize());
    let _ = HASH.set(value.clone());
    Ok(value)
}
impl ReplayDefinition {
    pub fn new(
        manifest: &DatasetManifestV2,
        extractor: Extractor,
        config: Config,
        seed: String,
        concurrency: u16,
    ) -> Result<Self> {
        manifest.verify()?;
        config.validate()?;
        metadata(&seed, 128)?;
        ensure!(
            concurrency == 1,
            "this CPU replay protocol supports concurrency=1 only"
        );
        let (name, version) = extractor.identity();
        let identity = ReplayIdentity {
            manifest_sha256: manifest.manifest_hash().into(),
            extractor,
            extractor_name: name.into(),
            extractor_version: version.into(),
            binary_sha256: binary_hash()?,
            source_sha256: semantic_general::kernel_fingerprint(),
            config_sha256: config.fingerprint()?,
            representation_version: REPRESENTATION_VERSION.into(),
            seed,
            concurrency,
            adapter_version: "oie.v1_prediction_adapter.1".into(),
        };
        let id = format!("replay-v2:{}", digest(&identity)?);
        Ok(Self {
            identity,
            config,
            id,
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn identity(&self) -> &ReplayIdentity {
        &self.identity
    }
    pub fn validate(&self, manifest: &DatasetManifestV2) -> Result<()> {
        self.validate_recorded(manifest)?;
        ensure!(
            self.identity.source_sha256 == semantic_general::kernel_fingerprint()
                && self.identity.binary_sha256 == binary_hash()?,
            "replay binary/source runtime mismatch"
        );
        Ok(())
    }
    /// Historical integrity checks must not require today's executable hash.
    pub(crate) fn validate_recorded(&self, manifest: &DatasetManifestV2) -> Result<()> {
        manifest.verify()?;
        self.config.validate()?;
        let (name, version) = self.identity.extractor.identity();
        ensure!(
            self.identity.manifest_sha256 == manifest.manifest_hash()
                && self.identity.extractor_name == name
                && self.identity.extractor_version == version
                && is_hash(&self.identity.source_sha256)
                && is_hash(&self.identity.binary_sha256)
                && self.identity.config_sha256 == self.config.fingerprint()?
                && self.identity.representation_version == REPRESENTATION_VERSION
                && self.identity.concurrency == 1
                && self.identity.adapter_version == "oie.v1_prediction_adapter.1"
                && self.id == format!("replay-v2:{}", digest(&self.identity)?),
            "replay runtime/config/fingerprint mismatch"
        );
        metadata(&self.identity.seed, 128)?;
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayError {
    ConfigurationFailed,
    ExtractionFailed,
    InvalidOutput,
    WorkerInterrupted,
}
impl ReplayError {
    pub fn retryable(self) -> bool {
        self == Self::WorkerInterrupted
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterDeferral {
    ConditionsNotRepresented,
    AmbiguousCategory,
    UnsupportedModality,
    InvalidV2Prediction,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Adaptation {
    Adapted { prediction: Prediction },
    Deferred { code: AdapterDeferral },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplayOutcome {
    Success {
        interpretation: Box<Interpretation>,
        adaptation: Adaptation,
    },
    Error {
        code: ReplayError,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayResult {
    pub replay_id: String,
    pub document_id: Uuid,
    pub evidence_id: Uuid,
    pub effective_config_sha256: Option<String>,
    pub outcome: ReplayOutcome,
    pub output_sha256: String,
}
fn item(manifest: &DatasetManifestV2, id: Uuid) -> Result<&DatasetItem> {
    manifest
        .selected()
        .find(|i| i.document.document_id == id)
        .ok_or_else(|| anyhow::anyhow!("document is not selected in sealed dataset"))
}

/// Per-execution validation of borrowed, immutable inputs. This does not cache
/// database authority, leases, permissions or commit state. A new execution must
/// construct a new context; persistence still uses the existing validation path.
pub struct PreparedReplay<'a> {
    manifest: &'a DatasetManifestV2,
    definition: &'a ReplayDefinition,
    selected: BTreeMap<Uuid, &'a DatasetItem>,
}
impl<'a> PreparedReplay<'a> {
    pub fn new(manifest: &'a DatasetManifestV2, definition: &'a ReplayDefinition) -> Result<Self> {
        definition.validate(manifest)?;
        Ok(Self {
            manifest,
            definition,
            selected: manifest
                .selected()
                .map(|i| (i.document.document_id, i))
                .collect(),
        })
    }
    fn item(&self, id: Uuid) -> Result<&'a DatasetItem> {
        self.selected
            .get(&id)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("document is not selected in sealed dataset"))
    }
    pub fn execute(&self, id: Uuid) -> Result<ReplayResult> {
        execute_validated_item(self.manifest, self.definition, self.item(id)?)
    }
    pub fn validate_result(&self, result: &ReplayResult) -> Result<()> {
        result.validate_item(self.definition, self.item(result.document_id)?)
    }
}
fn source(i: &DatasetItem) -> EvidenceText {
    EvidenceText {
        document_id: i.document.document_id,
        evidence_id: i.primary_evidence_id,
        title: i.document.title.clone(),
        body: i.document.body.clone(),
    }
}
fn effective_config(def: &ReplayDefinition, i: &DatasetItem) -> Result<Config> {
    match def.identity.extractor {
        Extractor::Baseline => Ok(def.config.clone()),
        Extractor::General => semantic_general::prepare_config(
            &i.document.title,
            &i.document.body,
            &def.config,
            Mode::Full,
        ),
    }
}
fn adapter(def: &ReplayDefinition, i: &DatasetItem, v: &Interpretation) -> Adaptation {
    // v1 has no explicit condition-presence field. Never invent an empty condition list.
    if !v.claims.is_empty() {
        return Adaptation::Deferred {
            code: AdapterDeferral::ConditionsNotRepresented,
        };
    }
    if v.mentions.iter().any(|m| m.categories.len() != 1) {
        return Adaptation::Deferred {
            code: AdapterDeferral::AmbiguousCategory,
        };
    }
    let prediction = Prediction {
        schema_version: SCHEMA_VERSION,
        document_id: i.document.document_id,
        evidence_id: i.primary_evidence_id,
        method: def.identity.extractor_name.clone(),
        version: def.identity.extractor_version.clone(),
        mentions: v
            .mentions
            .iter()
            .map(|m| MentionLabel {
                id: m.local_id.clone(),
                anchor: EvidenceAnchor {
                    document_id: i.document.document_id,
                    evidence_id: i.primary_evidence_id,
                    span: m.span.clone(),
                },
                category: Some(m.categories[0].clone()),
                identity: Identity::Undetermined,
            })
            .collect(),
        claims: vec![],
    };
    if prediction.validate(&source(i)).is_err() {
        Adaptation::Deferred {
            code: AdapterDeferral::InvalidV2Prediction,
        }
    } else {
        Adaptation::Adapted { prediction }
    }
}
impl ReplayResult {
    fn fingerprint(&self) -> Result<String> {
        digest(&(
            &self.replay_id,
            self.document_id,
            self.evidence_id,
            &self.effective_config_sha256,
            &self.outcome,
        ))
    }
    pub fn error(
        manifest: &DatasetManifestV2,
        def: &ReplayDefinition,
        id: Uuid,
        code: ReplayError,
    ) -> Result<Self> {
        let i = item(manifest, id)?;
        Self::error_item(def, i, code)
    }
    fn error_item(def: &ReplayDefinition, i: &DatasetItem, code: ReplayError) -> Result<Self> {
        let mut result = Self {
            replay_id: def.id.clone(),
            document_id: i.document.document_id,
            evidence_id: i.primary_evidence_id,
            effective_config_sha256: None,
            outcome: ReplayOutcome::Error { code },
            output_sha256: String::new(),
        };
        result.output_sha256 = result.fingerprint()?;
        Ok(result)
    }
    pub fn retryable(&self) -> bool {
        matches!(self.outcome,ReplayOutcome::Error{code} if code.retryable())
    }
    pub fn validate(&self, manifest: &DatasetManifestV2, def: &ReplayDefinition) -> Result<()> {
        self.validate_item(def, item(manifest, self.document_id)?)
    }
    fn validate_item(&self, def: &ReplayDefinition, i: &DatasetItem) -> Result<()> {
        self.validate_recorded_item(def, i)?;
        if matches!(self.outcome, ReplayOutcome::Success { .. }) {
            ensure!(
                self.effective_config_sha256.as_deref()
                    == Some(effective_config(def, i)?.fingerprint()?.as_str()),
                "effective configuration mismatch"
            );
        }
        Ok(())
    }
    pub(crate) fn validate_recorded(
        &self,
        manifest: &DatasetManifestV2,
        def: &ReplayDefinition,
    ) -> Result<()> {
        self.validate_recorded_item(def, item(manifest, self.document_id)?)
    }
    fn validate_recorded_item(&self, def: &ReplayDefinition, i: &DatasetItem) -> Result<()> {
        ensure!(
            self.document_id == i.document.document_id
                && self.replay_id == def.id
                && self.evidence_id == i.primary_evidence_id
                && self.output_sha256 == self.fingerprint()?,
            "replay result reference/fingerprint mismatch"
        );
        match &self.outcome {
            ReplayOutcome::Success {
                interpretation,
                adaptation,
            } => {
                interpretation.validate(&i.document.title, &i.document.body)?;
                // Cardinality/rank/state constraints missing from the old DTO remain checked at this boundary.
                ensure!(
                    interpretation.candidates.iter().all(|c| c.rank > 0
                        && matches!(
                            c.state.as_str(),
                            "candidate" | "requires_review" | "ambiguous" | "rejected"
                        )),
                    "invalid extractor candidate state"
                );
                ensure!(
                    self.effective_config_sha256.as_deref().is_some_and(is_hash)
                        && serde_json::to_vec(adaptation)?
                            == serde_json::to_vec(&adapter(def, i, interpretation))?,
                    "adapter/effective config mismatch"
                );
            }
            ReplayOutcome::Error { .. } => ensure!(
                self.effective_config_sha256.is_none(),
                "error output has conflicting configuration state"
            ),
        }
        Ok(())
    }
}
pub fn execute_item(
    manifest: &DatasetManifestV2,
    def: &ReplayDefinition,
    id: Uuid,
) -> Result<ReplayResult> {
    def.validate(manifest)?;
    let i = item(manifest, id)?;
    execute_validated_item(manifest, def, i)
}
fn execute_validated_item(
    manifest: &DatasetManifestV2,
    def: &ReplayDefinition,
    i: &DatasetItem,
) -> Result<ReplayResult> {
    let Ok(config) = effective_config(def, i) else {
        return ReplayResult::error_item(def, i, ReplayError::ConfigurationFailed);
    };
    let baseline = semantic::extract::RuleExtractor;
    let general = GeneralExtractor { mode: Mode::Full };
    let extractor: &dyn SemanticExtractor = match def.identity.extractor {
        Extractor::Baseline => &baseline,
        Extractor::General => &general,
    };
    let primary = &i.document.attributions[0].source_id;
    let Ok(output) = extractor.extract(
        &i.document.title,
        &i.document.body,
        primary,
        manifest.origin() == DatasetOrigin::Synthetic,
        &config,
    ) else {
        return ReplayResult::error_item(def, i, ReplayError::ExtractionFailed);
    };
    if output
        .validate(&i.document.title, &i.document.body)
        .is_err()
    {
        return ReplayResult::error_item(def, i, ReplayError::InvalidOutput);
    }
    let adaptation = adapter(def, i, &output);
    let mut result = ReplayResult {
        replay_id: def.id.clone(),
        document_id: i.document.document_id,
        evidence_id: i.primary_evidence_id,
        effective_config_sha256: Some(config.fingerprint()?),
        outcome: ReplayOutcome::Success {
            interpretation: Box::new(output),
            adaptation,
        },
        output_sha256: String::new(),
    };
    result.output_sha256 = result.fingerprint()?;
    result.validate_item(def, i)?;
    Ok(result)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitDecision {
    Insert,
    Identical,
    RetryableRecorded,
}
pub fn check_commit(
    existing: Option<&ReplayResult>,
    incoming: &ReplayResult,
) -> Result<CommitDecision> {
    if let Some(old) = existing {
        ensure!(
            old.replay_id == incoming.replay_id
                && old.document_id == incoming.document_id
                && old.output_sha256 == incoming.output_sha256
                && serde_json::to_vec(old)? == serde_json::to_vec(incoming)?,
            "replay output conflict; original result preserved"
        );
        Ok(CommitDecision::Identical)
    } else {
        Ok(if incoming.retryable() {
            CommitDecision::RetryableRecorded
        } else {
            CommitDecision::Insert
        })
    }
}
pub fn pending_items(
    manifest: &DatasetManifestV2,
    committed: &[ReplayResult],
) -> Result<Vec<Uuid>> {
    manifest.verify()?;
    let mut completed = BTreeSet::new();
    let mut execution = None;
    for r in committed {
        let selected = item(manifest, r.document_id)?;
        ensure!(
            r.evidence_id == selected.primary_evidence_id && r.output_sha256 == r.fingerprint()?,
            "committed result reference/fingerprint mismatch"
        );
        if let Some(id) = execution {
            ensure!(id == &r.replay_id, "mixed logical replay IDs");
        }
        execution = Some(&r.replay_id);
        if !r.retryable() {
            ensure!(
                completed.insert(r.document_id),
                "duplicate committed result"
            );
        }
    }
    Ok(manifest
        .selected()
        .map(|i| i.document.document_id)
        .filter(|id| !completed.contains(id))
        .collect())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Timing {
    pub document_id: Uuid,
    pub elapsed_ns: u64,
    pub peak_rss_bytes: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CoverageCount {
    pub documents: u64,
    pub successful_documents: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MicroQuality {
    pub scored_documents: u64,
    pub unscored_documents: u64,
    pub metrics: BTreeMap<String, scoring::Prf>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplaySummary {
    pub replay_id: String,
    pub total_evaluable_documents: u64,
    pub completed_documents: u64,
    pub pending_documents: u64,
    pub errors: u64,
    pub mentions: u64,
    pub claims: u64,
    pub generated_candidates: u64,
    pub known_link_proposals: u64,
    pub abstentions: u64,
    pub unsupported_sentences: u64,
    pub adapter_deferred_documents: u64,
    pub elapsed_ns: Option<u64>,
    pub p50_ns: Option<u64>,
    pub p95_ns: Option<u64>,
    pub peak_rss_bytes: Option<u64>,
    pub documents_per_second: Option<f64>,
    pub source_coverage: BTreeMap<String, CoverageCount>,
    pub domain_coverage: BTreeMap<String, CoverageCount>,
    pub leakage_warnings: u64,
    pub near_duplicate_review_pending: bool,
    pub output_conflicts: Option<u64>,
    pub reproducibility: Option<bool>,
    pub quality: Option<MicroQuality>,
    pub engineering_status: String,
    pub integration_status: String,
    pub research_status: String,
    pub human_evidence_status: String,
    pub automatic_source_activation: bool,
    pub automatic_identity_promotion: bool,
    pub automatic_fact_verification: bool,
}
fn ratio(n: u64, d: u64) -> scoring::Ratio {
    scoring::Ratio {
        numerator: n,
        denominator: d,
        value: (d > 0).then(|| n as f64 / d as f64),
    }
}
fn micro(tp: u64, fp: u64, miss: u64) -> scoring::Prf {
    scoring::Prf {
        tp,
        fp,
        fn_count: miss,
        precision: ratio(tp, tp + fp),
        recall: ratio(tp, tp + miss),
        f1: ratio(2 * tp, 2 * tp + fp + miss),
    }
}
pub fn summarize(
    manifest: &DatasetManifestV2,
    def: &ReplayDefinition,
    outputs: &[ReplayResult],
    timings: &[Timing],
) -> Result<ReplaySummary> {
    summarize_with_gold(manifest, def, outputs, timings, &BTreeMap::new())
}
pub fn summarize_with_gold(
    manifest: &DatasetManifestV2,
    def: &ReplayDefinition,
    outputs: &[ReplayResult],
    timings: &[Timing],
    gold: &BTreeMap<Uuid, Gold>,
) -> Result<ReplaySummary> {
    def.validate(manifest)?;
    let mut seen = BTreeSet::new();
    let mut total_mentions = 0;
    let mut claims = 0;
    let mut candidates = 0;
    let mut proposals = 0;
    let mut abstentions = 0;
    let mut unsupported = 0;
    let mut errors = 0;
    let mut deferred = 0;
    let mut coverage = BTreeMap::<String, CoverageCount>::new();
    let mut domains = BTreeMap::<String, CoverageCount>::new();
    let mut quality = BTreeMap::<String, (u64, u64, u64)>::new();
    let mut scored = 0;
    let mut human_claimed = false;
    for id in gold.keys() {
        item(manifest, *id)?;
    }
    for r in outputs {
        r.validate(manifest, def)?;
        ensure!(
            !r.retryable() && seen.insert(r.document_id),
            "summary requires unique terminal committed outputs"
        );
    }
    for i in manifest.selected() {
        let result = outputs
            .iter()
            .find(|r| r.document_id == i.document.document_id);
        let success = matches!(
            result.map(|r| &r.outcome),
            Some(ReplayOutcome::Success { .. })
        );
        for s in i
            .document
            .attributions
            .iter()
            .map(|a| a.source_id.clone())
            .collect::<BTreeSet<_>>()
        {
            let c = coverage.entry(s).or_insert(CoverageCount {
                documents: 0,
                successful_documents: 0,
            });
            c.documents += 1;
            c.successful_documents += u64::from(success);
        }
        for domain in i
            .document
            .attributions
            .iter()
            .map(|a| a.domain.clone().unwrap_or_else(|| "unclassified".into()))
            .collect::<BTreeSet<_>>()
        {
            let c = domains.entry(domain).or_insert(CoverageCount {
                documents: 0,
                successful_documents: 0,
            });
            c.documents += 1;
            c.successful_documents += u64::from(success);
        }
        let Some(result) = result else { continue };
        match &result.outcome {
            ReplayOutcome::Error { .. } => errors += 1,
            ReplayOutcome::Success {
                interpretation: v,
                adaptation,
            } => {
                total_mentions += v.mentions.len() as u64;
                claims += v.claims.len() as u64;
                candidates += v.candidates.len() as u64;
                unsupported += v.unsupported_sentences as u64;
                proposals += v
                    .candidates
                    .iter()
                    .filter(|c| c.state == "candidate" && c.identifier.is_some())
                    .count() as u64;
                abstentions += v
                    .mentions
                    .iter()
                    .filter(|m| {
                        v.candidates
                            .iter()
                            .filter(|c| {
                                c.mention_id == m.local_id
                                    && c.state == "candidate"
                                    && c.identifier.is_some()
                            })
                            .count()
                            != 1
                    })
                    .count() as u64;
                match adaptation {
                    Adaptation::Deferred { .. } => deferred += 1,
                    Adaptation::Adapted { prediction } => {
                        if let Some(g) = gold.get(&i.document.document_id) {
                            let s = scoring::score(&source(i), g, prediction)?;
                            scored += 1;
                            human_claimed |= g.provenance.kind == AnnotatorKind::HumanClaimed;
                            for (name, p) in [
                                ("mentions", s.mentions),
                                ("typed_mentions", s.typed_mentions),
                                ("identity_links", s.identity_links),
                                ("nil", s.nil),
                                ("full_claim", s.full_claim),
                            ] {
                                let counts = quality.entry(name.into()).or_default();
                                counts.0 += p.tp;
                                counts.1 += p.fp;
                                counts.2 += p.fn_count;
                            }
                        }
                    }
                }
            }
        }
    }
    let mut time_ids = BTreeSet::new();
    for t in timings {
        ensure!(
            seen.contains(&t.document_id) && time_ids.insert(t.document_id),
            "timing reference/duplicate mismatch"
        );
    }
    let complete_timing = !outputs.is_empty() && timings.len() == outputs.len();
    let mut times = timings.iter().map(|t| t.elapsed_ns).collect::<Vec<_>>();
    times.sort();
    let elapsed = if complete_timing {
        Some(
            times
                .iter()
                .try_fold(0u64, |a, b| a.checked_add(*b))
                .ok_or_else(|| anyhow::anyhow!("timing overflow"))?,
        )
    } else {
        None
    };
    let percentile = |p: usize| {
        if complete_timing {
            Some(times[(times.len() * p).div_ceil(100) - 1])
        } else {
            None
        }
    };
    Ok(ReplaySummary {
        replay_id: def.id.clone(),
        total_evaluable_documents: manifest.selected().count() as u64,
        completed_documents: outputs.len() as u64,
        pending_documents: manifest.selected().count() as u64 - outputs.len() as u64,
        errors,
        mentions: total_mentions,
        claims,
        generated_candidates: candidates,
        known_link_proposals: proposals,
        abstentions,
        unsupported_sentences: unsupported,
        adapter_deferred_documents: deferred,
        elapsed_ns: elapsed,
        p50_ns: percentile(50),
        p95_ns: percentile(95),
        peak_rss_bytes: if complete_timing && timings.iter().all(|t| t.peak_rss_bytes.is_some()) {
            timings.iter().filter_map(|t| t.peak_rss_bytes).max()
        } else {
            None
        },
        documents_per_second: elapsed
            .filter(|n| *n > 0)
            .map(|n| outputs.len() as f64 * 1e9 / n as f64),
        source_coverage: coverage,
        domain_coverage: domains,
        leakage_warnings: manifest
            .items()
            .iter()
            .map(|i| i.findings.len() as u64)
            .sum(),
        near_duplicate_review_pending: manifest.near_duplicate_review_pending(),
        output_conflicts: None,
        reproducibility: None,
        quality: (!gold.is_empty()).then(|| MicroQuality {
            scored_documents: scored,
            unscored_documents: manifest.selected().count() as u64 - scored,
            metrics: quality
                .into_iter()
                .map(|(name, (tp, fp, miss))| (name, micro(tp, fp, miss)))
                .collect(),
        }),
        engineering_status: "COMPUTED".into(),
        integration_status: "NOT_ASSERTED".into(),
        research_status: "INCONCLUSIVE".into(),
        human_evidence_status: if human_claimed {
            "UNVERIFIED_DECLARATION"
        } else {
            "ABSENT"
        }
        .into(),
        automatic_source_activation: false,
        automatic_identity_promotion: false,
        automatic_fact_verification: false,
    })
}
