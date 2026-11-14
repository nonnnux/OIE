use crate::{coordination::backoff_ms, knowledge::stable_id, normalize::sha256};
use anyhow::{Result, ensure};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::BTreeMap, time::Duration};
use uuid::Uuid;

pub const GRAPH_SCHEMA_VERSION: i32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: String,
    pub known_at_us: i64,
    pub properties: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphEdge {
    pub id: String,
    pub kind: String,
    pub from: String,
    pub to: String,
    pub known_at_us: i64,
    pub provenance: Value,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct GraphBatch {
    pub nodes: BTreeMap<String, GraphNode>,
    pub edges: BTreeMap<String, GraphEdge>,
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("graph payload missing bounded metadata field"))
}
fn time(value: &Value, key: &str) -> Result<i64> {
    Ok(DateTime::parse_from_rfc3339(text(value, key)?)?.timestamp_micros())
}
fn pick(value: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .map(|key| (key.to_string(), value[*key].clone()))
            .collect(),
    )
}
fn gid(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

impl GraphNode {
    pub fn encoded(&self) -> Result<(String, String)> {
        let payload = serde_json::to_string(&(GRAPH_SCHEMA_VERSION, self))?;
        let hash = sha256(payload.as_bytes());
        Ok((payload, hash))
    }
}
impl GraphEdge {
    pub fn encoded(&self) -> Result<(String, String)> {
        let payload = serde_json::to_string(&(GRAPH_SCHEMA_VERSION, self))?;
        let hash = sha256(payload.as_bytes());
        Ok((payload, hash))
    }
}
impl GraphBatch {
    pub(crate) fn node(
        &mut self,
        id: String,
        kind: &str,
        known: i64,
        properties: Value,
    ) -> Result<String> {
        let node = GraphNode {
            id: id.clone(),
            kind: kind.into(),
            known_at_us: known,
            properties,
        };
        if let Some(old) = self.nodes.get(&id) {
            ensure!(
                old.encoded()?.1 == node.encoded()?.1,
                "immutable graph node identity conflict"
            );
        } else {
            self.nodes.insert(id.clone(), node);
        }
        Ok(id)
    }
    pub(crate) fn edge(
        &mut self,
        kind: &str,
        from: &str,
        to: &str,
        known: i64,
        provenance: Value,
    ) -> Result<()> {
        let id = stable_id("edge", &(1, kind, from, to, known, &provenance))?;
        self.edges.entry(id.clone()).or_insert(GraphEdge {
            id,
            kind: kind.into(),
            from: from.into(),
            to: to.into(),
            known_at_us: known,
            provenance,
        });
        Ok(())
    }
    pub(crate) fn base(&mut self, snapshot: &Value) -> Result<()> {
        ensure!(!snapshot.is_null(), "graph snapshot unavailable");
        let source = &snapshot["source"];
        let revision = &snapshot["revision"];
        let s = self.node(
            gid("source", text(source, "id")?),
            "Source",
            time(source, "registered_at")?,
            pick(source, &["id"]),
        )?;
        let r = self.node(
            gid("revision", text(revision, "id")?),
            "SourceRevision",
            time(revision, "known_at")?,
            pick(
                revision,
                &[
                    "id",
                    "source_id",
                    "recorded_at",
                    "config_sha256",
                    "name",
                    "category",
                ],
            ),
        )?;
        self.edge(
            "HAS_REVISION",
            &s,
            &r,
            time(revision, "known_at")?,
            json!({"source_revision_id":revision["id"],"basis":"registry_snapshot"}),
        )?;
        if snapshot["observation"].is_null() {
            return Ok(());
        }
        let observation = &snapshot["observation"];
        let o = self.node(
            gid("observation", text(observation, "id")?),
            "Observation",
            time(observation, "received_at")?,
            observation.clone(),
        )?;
        self.edge(
            "COLLECTED_FROM",
            &o,
            &r,
            time(observation, "received_at")?,
            json!({"observation_id":observation["id"],"basis":"direct_http_observation"}),
        )?;
        if snapshot["evidence"].is_null() {
            return Ok(());
        }
        let evidence = &snapshot["evidence"];
        let document = &snapshot["document"];
        let known = time(snapshot, "known_at")?;
        let d = self.node(
            gid("document", text(document, "id")?),
            "Document",
            time(document, "first_ingested_at")?,
            document.clone(),
        )?;
        let e = self.node(
            gid("evidence", text(evidence, "id")?),
            "Evidence",
            known,
            pick(
                evidence,
                &[
                    "id",
                    "document_id",
                    "fetch_id",
                    "item_locator",
                    "observed_at",
                    "reported_published_at",
                    "reported_modified_at",
                ],
            ),
        )?;
        let proof = json!({"evidence_id":evidence["id"],"basis":"recorded_source_item"});
        self.edge("PUBLISHED_BY", &d, &s, known, proof.clone())?;
        self.edge("SUPPORTED_BY", &d, &e, known, proof.clone())?;
        self.edge("OBSERVED_IN", &e, &o, known, proof)?;
        Ok(())
    }
    fn claim_node(&mut self, claim: &Value) -> Result<String> {
        self.node(
            text(claim, "id")?.into(),
            "Claim",
            time(claim, "recorded_at")?,
            claim.clone(),
        )
    }
    pub fn add(&mut self, kind: &str, payload: &Value) -> Result<()> {
        if kind == "semantic" {
            ensure!(
                payload["semantic_schema_version"] == crate::semantic::SCHEMA_VERSION,
                "unsupported semantic schema"
            );
            let incoming: GraphBatch = serde_json::from_value(payload["batch"].clone())?;
            ensure!(
                incoming.bounded()?,
                "semantic envelope exceeds projection budget"
            );
            for mut n in incoming.nodes.into_values() {
                if let Some(keys) = payload["visibility_keys"][&n.id].as_array() {
                    for key in keys {
                        let stamp = payload["visibility_times"][key
                            .as_str()
                            .ok_or_else(|| anyhow::anyhow!("invalid publication key"))?]
                        .as_str()
                        .ok_or_else(|| {
                            anyhow::anyhow!("semantic publication is not commit-confirmed")
                        })?;
                        n.known_at_us = n
                            .known_at_us
                            .max(DateTime::parse_from_rfc3339(stamp)?.timestamp_micros());
                    }
                }
                self.node(n.id, &n.kind, n.known_at_us, n.properties)?;
            }
            for e in incoming.edges.into_values() {
                ensure!(
                    e.id == stable_id(
                        "edge",
                        &(1, &e.kind, &e.from, &e.to, e.known_at_us, &e.provenance)
                    )?,
                    "semantic edge hash mismatch"
                );
                let at = e
                    .known_at_us
                    .max(self.nodes.get(&e.from).map_or(0, |n| n.known_at_us))
                    .max(self.nodes.get(&e.to).map_or(0, |n| n.known_at_us));
                self.edge(&e.kind, &e.from, &e.to, at, e.provenance)?;
            }
            return Ok(());
        }
        if kind != "claim" {
            ensure!(
                matches!(kind, "revision" | "observation" | "evidence"),
                "unsupported graph outbox kind"
            );
            return self.base(payload);
        }
        let claim = &payload["claim"];
        let c = self.claim_node(claim)?;
        for support in payload["support"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing support array"))?
        {
            self.base(&support["snapshot"])?;
            let evidence_id = text(support, "evidence_id")?;
            let e = gid("evidence", evidence_id);
            let known = time(support, "recorded_at")?;
            let proof = pick(
                support,
                &[
                    "evidence_id",
                    "stance",
                    "independence",
                    "lineage_key",
                    "origin_evidence_id",
                ],
            );
            self.edge(
                if support["stance"] == "contradicts" {
                    "CONTRADICTED_BY"
                } else {
                    "SUPPORTED_BY"
                },
                &c,
                &e,
                known,
                proof.clone(),
            )?;
            let doc = gid("document", text(&support["snapshot"]["document"], "id")?);
            self.edge("DERIVED_FROM", &c, &doc, known, proof.clone())?;
            if support["snapshot"]["source"]["id"] == claim["source_id"]
                && support["stance"] == "supports"
            {
                let revision = gid("revision", text(&support["snapshot"]["revision"], "id")?);
                self.edge("ASSERTED_BY", &c, &revision, known, proof)?;
            }
        }
        for entity in payload["entities"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing entity array"))?
        {
            let id = self.node(
                text(entity, "id")?.into(),
                "Entity",
                time(entity, "recorded_at")?,
                entity.clone(),
            )?;
            let evidence = gid("evidence", text(entity, "evidence_id")?);
            if self.nodes.contains_key(&evidence) {
                self.edge("SUPPORTED_BY",&id,&evidence,time(entity,"recorded_at")?,json!({"evidence_id":entity["evidence_id"],"basis":"explicit_identifier_assertion_not_name_similarity"}))?;
            }
        }
        for mention in payload["mentions"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing mention array"))?
        {
            let mut props = mention.clone();
            props.as_object_mut().unwrap().remove("role");
            props.as_object_mut().unwrap().remove("linked_at");
            let m = self.node(
                text(mention, "id")?.into(),
                "Mention",
                time(mention, "recorded_at")?,
                props,
            )?;
            let proof = json!({"evidence_id":mention["evidence_id"],"role":mention["role"],"resolution_state":mention["resolution_state"]});
            self.edge(
                "REFERS_TO",
                &c,
                &m,
                time(mention, "linked_at")?,
                proof.clone(),
            )?;
            if let Some(entity) = mention["entity_id"].as_str() {
                self.edge(
                    "REFERS_TO",
                    &m,
                    entity,
                    time(mention, "recorded_at")?,
                    proof.clone(),
                )?;
                self.edge("REFERS_TO", &c, entity, time(mention, "linked_at")?, proof)?;
            }
        }
        if !payload["previous"].is_null() {
            let previous = self.claim_node(&payload["previous"])?;
            self.edge("SUPERSEDES",&c,&previous,time(claim,"recorded_at")?,json!({"evidence_id":claim["primary_evidence_id"],"basis":claim["revision_reason"]}))?;
        }
        for review in payload["reviews"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing review array"))?
        {
            let r = self.node(
                text(review, "id")?.into(),
                "VerificationReview",
                time(review, "recorded_at")?,
                pick(
                    review,
                    &[
                        "id",
                        "claim_id",
                        "state",
                        "actor",
                        "evidence_ids",
                        "recorded_at",
                    ],
                ),
            )?;
            self.edge(
                "ASSESSES",
                &r,
                &c,
                time(review, "recorded_at")?,
                json!({"evidence_ids":review["evidence_ids"],"basis":"explicit_operator_review"}),
            )?;
            for evidence in review["evidence_ids"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("missing review evidence"))?
            {
                self.edge(
                    "SUPPORTED_BY",
                    &r,
                    &gid(
                        "evidence",
                        evidence
                            .as_str()
                            .ok_or_else(|| anyhow::anyhow!("invalid review evidence"))?,
                    ),
                    time(review, "recorded_at")?,
                    json!({"evidence_id":evidence,"basis":"operator_verification_attestation"}),
                )?;
            }
        }
        for event in payload["events"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing event array"))?
        {
            let e = self.node(
                text(event, "id")?.into(),
                "Event",
                time(event, "recorded_at")?,
                event.clone(),
            )?;
            self.edge("DERIVED_FROM",&e,&c,time(event,"recorded_at")?,json!({"evidence_id":event["evidence_id"],"basis":"reported_event_not_verified_occurrence"}))?;
        }
        Ok(())
    }
    pub fn wire(&self) -> Result<(Vec<Value>, Vec<Value>)> {
        let nodes=self.nodes.values().map(|n|{let(payload,hash)=n.encoded()?;Ok(json!({"id":n.id,"kind":n.kind,"known":n.known_at_us,"payload":payload,"hash":hash}))}).collect::<Result<Vec<_>>>()?;
        let edges=self.edges.values().map(|e|{let(payload,hash)=e.encoded()?;Ok(json!({"id":e.id,"kind":e.kind,"from":e.from,"to":e.to,"known":e.known_at_us,"payload":payload,"hash":hash}))}).collect::<Result<Vec<_>>>()?;
        Ok((nodes, edges))
    }
    pub(crate) fn bounded(&self) -> Result<bool> {
        Ok(self.nodes.len() <= 2000
            && self.edges.len() <= 4000
            && serde_json::to_vec(&self.wire()?)?.len() <= 4 * 1024 * 1024)
    }
}

pub struct ProjectionLease {
    pub namespace: Uuid,
    pub token: Uuid,
    pub owner: String,
    pub ids: Vec<i64>,
    pub batch: GraphBatch,
}

pub async fn create_target(pool: &PgPool, label: &str) -> Result<Uuid> {
    ensure!(
        !label.is_empty() && label.len() <= 128,
        "target label must be bounded"
    );
    let namespace = Uuid::new_v4();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO projection_targets(namespace,label,owner_key) VALUES($1,$2,oie_graph_owner())",
    )
    .bind(namespace)
    .bind(label)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO audit_events(id,actor,action,details) VALUES($1,current_user,'projection_target_created',$2)").bind(Uuid::new_v4()).bind(json!({"namespace":namespace})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(namespace)
}

pub async fn claim(
    pool: &PgPool,
    namespace: Uuid,
    limit: i64,
    lease_secs: i64,
) -> Result<Option<ProjectionLease>> {
    ensure!(
        (1..=100).contains(&limit) && (1..=120).contains(&lease_secs),
        "invalid projection batch/lease bound"
    );
    let semantics: bool =
        sqlx::query_scalar("SELECT to_regclass('semantic_publications') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if semantics {
        crate::semantic::store::confirm_pending(pool, 100).await?;
    }
    let mut tx = pool.begin().await?;
    let (busy,waiting,owner,valid):(bool,bool,String,bool)=sqlx::query_as("SELECT active_token IS NOT NULL AND lease_until>clock_timestamp(),available_at>clock_timestamp(),owner_key,owner_key=oie_graph_owner() FROM projection_targets WHERE namespace=$1 FOR UPDATE")
        .bind(namespace).fetch_one(&mut *tx).await?;
    ensure!(
        valid,
        "projection target belongs to another restored database; create a fresh target"
    );
    if busy || waiting {
        return Ok(None);
    }
    let select = if semantics {
        r#"
      SELECT o.id,o.schema_version,o.kind,CASE WHEN o.kind='semantic' THEN o.payload||jsonb_build_object('visibility_times',
       (SELECT jsonb_object_agg(p.id,p.confirmed_at) FROM semantic_publications p WHERE p.id IN(SELECT d.value FROM jsonb_each(o.payload->'visibility_keys') k CROSS JOIN LATERAL jsonb_array_elements_text(k.value) d))) ELSE o.payload END
      FROM graph_outbox o WHERE NOT EXISTS(SELECT 1 FROM projection_receipts r WHERE r.namespace=$1 AND r.outbox_id=o.id)
       AND (o.kind<>'semantic' OR NOT EXISTS(SELECT 1 FROM jsonb_each(o.payload->'visibility_keys') k CROSS JOIN LATERAL jsonb_array_elements_text(k.value) d LEFT JOIN semantic_publications p ON p.id=d.value WHERE p.confirmed_at IS NULL))
      ORDER BY o.id LIMIT $2
    "#
    } else {
        "SELECT id,schema_version,kind,payload FROM graph_outbox o WHERE NOT EXISTS(SELECT 1 FROM projection_receipts r WHERE r.namespace=$1 AND r.outbox_id=o.id) ORDER BY id LIMIT $2"
    };
    let rows: Vec<(i64, i32, String, Value)> = sqlx::query_as(select)
        .bind(namespace)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
    let mut ids = vec![];
    let mut batch = GraphBatch::default();
    for (id, version, kind, payload) in rows {
        ensure!(
            version == GRAPH_SCHEMA_VERSION,
            "unsupported graph schema version"
        );
        let mut candidate = batch.clone();
        candidate.add(&kind, &payload)?;
        if !candidate.bounded()? {
            ensure!(
                !ids.is_empty(),
                "single projection payload exceeds bounded batch size"
            );
            break;
        }
        ids.push(id);
        batch = candidate;
    }
    if ids.is_empty() {
        sqlx::query("UPDATE projection_targets SET active_token=NULL,active_ids='{}',lease_until=NULL WHERE namespace=$1").bind(namespace).execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok(None);
    }
    let token = Uuid::new_v4();
    sqlx::query("UPDATE projection_targets SET active_token=$2,active_ids=$3,lease_until=clock_timestamp()+$4*interval '1 second' WHERE namespace=$1")
        .bind(namespace).bind(token).bind(&ids).bind(lease_secs as f64).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(ProjectionLease {
        namespace,
        token,
        owner,
        ids,
        batch,
    }))
}

pub async fn acknowledge(pool: &PgPool, lease: &ProjectionLease) -> Result<()> {
    let mut tx = pool.begin().await?;
    let valid:Option<bool>=sqlx::query_scalar("SELECT active_token=$2 AND active_ids=$3 AND lease_until>clock_timestamp() AND owner_key=oie_graph_owner() FROM projection_targets WHERE namespace=$1 FOR UPDATE")
        .bind(lease.namespace).bind(lease.token).bind(&lease.ids).fetch_optional(&mut *tx).await?;
    ensure!(
        valid == Some(true),
        "projection lease lost; Neo4j commit may be replayed safely"
    );
    sqlx::query("INSERT INTO projection_receipts(namespace,outbox_id) SELECT $1,unnest($2::bigint[]) ON CONFLICT DO NOTHING").bind(lease.namespace).bind(&lease.ids).execute(&mut *tx).await?;
    let mut objects = vec![];
    for n in lease.batch.nodes.values() {
        objects.push(("node", n.id.clone(), n.encoded()?.1));
    }
    for e in lease.batch.edges.values() {
        objects.push(("edge", e.id.clone(), e.encoded()?.1));
    }
    if !objects.is_empty() {
        let mut query = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "INSERT INTO projection_objects(namespace,object_kind,id,payload_sha256) ",
        );
        query.push_values(&objects, |mut row, (kind, id, hash)| {
            row.push_bind(lease.namespace)
                .push_bind(*kind)
                .push_bind(id)
                .push_bind(hash);
        });
        query
            .push(" ON CONFLICT DO NOTHING")
            .build()
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE projection_targets SET active_token=NULL,active_ids='{}',lease_until=NULL,retry_attempt=0,last_error_code=NULL,last_success_at=clock_timestamp(),available_at=clock_timestamp(),checkpoint_id=GREATEST(checkpoint_id,$2) WHERE namespace=$1")
        .bind(lease.namespace).bind(lease.ids.iter().max().copied().unwrap_or(0)).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn fail(pool: &PgPool, lease: &ProjectionLease, code: &str) -> Result<()> {
    let mut tx = pool.begin().await?;
    let attempt:Option<i32>=sqlx::query_scalar("SELECT retry_attempt FROM projection_targets WHERE namespace=$1 AND active_token=$2 FOR UPDATE").bind(lease.namespace).bind(lease.token).fetch_optional(&mut *tx).await?;
    if let Some(attempt) = attempt {
        let delay = backoff_ms(1000, attempt as u32 + 1, lease.token.as_u128()).min(30_000);
        sqlx::query("UPDATE projection_targets SET active_token=NULL,active_ids='{}',lease_until=NULL,retry_attempt=$3,last_error_code=$4,available_at=clock_timestamp()+$5*interval '1 millisecond' WHERE namespace=$1 AND active_token=$2")
            .bind(lease.namespace).bind(lease.token).bind((attempt+1).min(16)).bind(code).bind(delay as f64).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn health(pool: &PgPool, namespace: Uuid) -> Result<Value> {
    let target:Value=sqlx::query_scalar("SELECT (to_jsonb(t)-'active_token'-'active_ids'-'owner_key')||jsonb_build_object('owner_matches',owner_key=oie_graph_owner(),'completed_events',(SELECT COUNT(*) FROM projection_receipts WHERE namespace=t.namespace),'pending_events',(SELECT COUNT(*) FROM graph_outbox o WHERE NOT EXISTS(SELECT 1 FROM projection_receipts r WHERE r.namespace=t.namespace AND r.outbox_id=o.id)),'oldest_pending_seconds',(SELECT EXTRACT(EPOCH FROM clock_timestamp()-MIN(o.recorded_at)) FROM graph_outbox o WHERE NOT EXISTS(SELECT 1 FROM projection_receipts r WHERE r.namespace=t.namespace AND r.outbox_id=o.id)),'expected_nodes',(SELECT COUNT(*) FROM projection_objects WHERE namespace=t.namespace AND object_kind='node'),'expected_edges',(SELECT COUNT(*) FROM projection_objects WHERE namespace=t.namespace AND object_kind='edge')) FROM projection_targets t WHERE namespace=$1")
        .bind(namespace).fetch_one(pool).await?;
    Ok(target)
}

pub async fn expected_fingerprint(
    pool: &PgPool,
    namespace: Uuid,
) -> Result<crate::neo4j::GraphFingerprint> {
    use sha2::{Digest, Sha256};
    let mut counts = [0_u64; 2];
    let mut digests = Vec::new();
    for (index, kind) in ["node", "edge"].into_iter().enumerate() {
        let mut hash = Sha256::new();
        let mut cursor = String::new();
        loop {
            let rows:Vec<(String,String)>=sqlx::query_as("SELECT id,payload_sha256 FROM projection_objects WHERE namespace=$1 AND object_kind=$2 AND id>$3 ORDER BY id LIMIT 500")
                .bind(namespace).bind(kind).bind(&cursor).fetch_all(pool).await?;
            if rows.is_empty() {
                break;
            }
            for (id, payload) in rows {
                hash.update(format!("{id}:{payload}\n"));
                counts[index] += 1;
                cursor = id;
            }
        }
        digests.push(format!("{:x}", hash.finalize()));
    }
    Ok(crate::neo4j::GraphFingerprint {
        nodes: counts[0],
        edges: counts[1],
        node_sha256: digests[0].clone(),
        edge_sha256: digests[1].clone(),
    })
}

pub async fn verify(
    pool: &PgPool,
    client: &crate::neo4j::Neo4jClient,
    namespace: Uuid,
) -> Result<Value> {
    let status = health(pool, namespace).await?;
    ensure!(
        status["owner_matches"] == true,
        "projection owner mismatch; create a fresh namespace after restore"
    );
    let expected = expected_fingerprint(pool, namespace).await?;
    let actual = client.fingerprint(namespace).await?;
    Ok(
        serde_json::json!({"ok":expected==actual && status["pending_events"]==0,"health":status,"expected":expected,"actual":actual,"comparison":"IDs and immutable payload hashes, namespace excluded; run with a quiescent projector for a stable cross-store comparison"}),
    )
}

pub async fn project_once(
    pool: &PgPool,
    client: &crate::neo4j::Neo4jClient,
    namespace: Uuid,
    limit: i64,
) -> Result<bool> {
    let Some(lease) = claim(pool, namespace, limit, 30).await? else {
        return Ok(false);
    };
    let result = client.apply(namespace, &lease.owner, &lease.batch).await;
    match result {
        Ok(()) => {
            acknowledge(pool, &lease).await?;
            tracing::info!(%namespace,events=lease.ids.len(),nodes=lease.batch.nodes.len(),edges=lease.batch.edges.len(),"graph projection committed and checkpointed");
            Ok(true)
        }
        Err(_) => {
            fail(pool, &lease, "neo4j_unavailable_or_rejected").await?;
            anyhow::bail!("neo4j_unavailable_or_rejected; authoritative evidence retained")
        }
    }
}

pub async fn worker(
    pool: PgPool,
    client: crate::neo4j::Neo4jClient,
    namespace: Uuid,
    once: bool,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    loop {
        if *shutdown.borrow() {
            return Ok(());
        }
        match project_once(&pool, &client, namespace, 50).await {
            Ok(true) => continue,
            Ok(false) if once => return Ok(()),
            Ok(false) => {}
            Err(error) if once => return Err(error),
            Err(_) => {
                tracing::warn!(%namespace,error_code="projection_retry","graph projection will retry with persisted backoff")
            }
        }
        tokio::select! {_=shutdown.changed()=>return Ok(()),_=tokio::time::sleep(Duration::from_secs(1))=>{}}
    }
}
