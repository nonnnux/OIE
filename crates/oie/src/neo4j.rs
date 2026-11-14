use crate::projection::{GRAPH_SCHEMA_VERSION, GraphBatch, GraphEdge, GraphNode};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct Neo4jClient {
    endpoint: url::Url,
    user: String,
    password: String,
    http: reqwest::Client,
    ready: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GraphFingerprint {
    pub nodes: u64,
    pub edges: u64,
    pub node_sha256: String,
    pub edge_sha256: String,
}

const APPLY: &str = r#"
MERGE (guard:OIEProjection {namespace:$namespace,owner:$owner,schema_version:1})
WITH guard
CALL {
 WITH guard
 UNWIND $nodes AS row
 MERGE (n:OIERecord {namespace:$namespace,id:row.id,payload_sha256:row.hash})
 ON CREATE SET n.kind=row.kind,n.known_at_us=row.known,n.payload_json=row.payload,n.schema_version=1
 RETURN count(*) AS nodes_applied
}
CALL {
 WITH guard
 UNWIND $edges AS row
 MATCH (a:OIERecord {namespace:$namespace,id:row.from}),(b:OIERecord {namespace:$namespace,id:row.to})
 MERGE (a)-[r:OIE_LINK {namespace:$namespace,id:row.id,payload_sha256:row.hash}]->(b)
 ON CREATE SET r.kind=row.kind,r.known_at_us=row.known,r.payload_json=row.payload,r.schema_version=1
 RETURN count(*) AS edges_applied
}
WITH guard,nodes_applied,edges_applied
FOREACH (_ IN CASE WHEN nodes_applied=size($nodes) AND edges_applied=size($edges) THEN [] ELSE [1] END |
 CREATE (:OIEProjection {namespace:$namespace}))
RETURN nodes_applied,edges_applied
"#;
const ADJACENT: &str = r#"
UNWIND $frontier AS root_id
CALL {
 WITH root_id
 MATCH (a:OIERecord {namespace:$namespace,id:root_id})-[r:OIE_LINK]-(b:OIERecord)
 WHERE b.namespace=$namespace AND r.namespace=$namespace
 AND ($as_of IS NULL OR (a.known_at_us<=$as_of AND r.known_at_us<=$as_of AND b.known_at_us<=$as_of))
 RETURN r.payload_json AS edge,b.payload_json AS node
 ORDER BY r.id LIMIT $fanout
}
RETURN DISTINCT edge,node LIMIT $limit
"#;

impl Neo4jClient {
    pub fn new(base: &str, user: &str, password: &str, database: &str) -> Result<Self> {
        let mut endpoint = url::Url::parse(base)?;
        ensure!(
            endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none(),
            "Neo4j URL must not contain credentials/query/fragment"
        );
        ensure!(
            matches!(endpoint.scheme(), "http" | "https")
                && endpoint.host_str().is_some_and(|h| h
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())),
            "Neo4j transport requires a loopback IP literal"
        );
        ensure!(
            !user.is_empty()
                && !password.is_empty()
                && !database.is_empty()
                && database
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "Neo4j credentials/database missing or invalid"
        );
        endpoint.set_path(&format!("/db/{database}/query/v2"));
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(5))
            .connect_timeout(Duration::from_secs(2))
            .build()?;
        Ok(Self {
            endpoint,
            user: user.into(),
            password: password.into(),
            http,
            ready: Arc::new(AtomicBool::new(false)),
        })
    }
    pub fn from_env() -> Result<Option<Self>> {
        let Ok(password) = std::env::var("NEO4J_PASSWORD") else {
            return Ok(None);
        };
        Self::new(
            &std::env::var("NEO4J_HTTP_URL").unwrap_or_else(|_| "http://127.0.0.1:7474".into()),
            &std::env::var("NEO4J_USER").unwrap_or_else(|_| "neo4j".into()),
            &password,
            &std::env::var("NEO4J_DATABASE").unwrap_or_else(|_| "neo4j".into()),
        )
        .map(Some)
    }
    pub(crate) async fn query(
        &self,
        statement: &'static str,
        parameters: Value,
    ) -> Result<Vec<Vec<Value>>> {
        let data = serde_json::to_vec(&json!({"statement":statement,"parameters":parameters}))?;
        ensure!(
            data.len() <= 5 * 1024 * 1024,
            "graph request budget exceeded"
        );
        let mut response = self
            .http
            .post(self.endpoint.clone())
            .basic_auth(&self.user, Some(&self.password))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .body(data)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("neo4j_transport_unavailable"))?;
        ensure!(response.status().is_success(), "neo4j_http_rejected");
        let mut bytes = vec![];
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("neo4j_response_incomplete"))?
        {
            ensure!(
                bytes.len() + chunk.len() <= 8 * 1024 * 1024,
                "Neo4j response budget exceeded"
            );
            bytes.extend_from_slice(&chunk);
        }
        let result: Value = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("neo4j_invalid_response"))?;
        ensure!(
            result
                .get("errors")
                .is_none_or(|e| e.as_array().is_some_and(Vec::is_empty)),
            "neo4j_query_rejected"
        );
        let values = result["data"]["values"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("neo4j_invalid_response"))?;
        values
            .iter()
            .map(|v| {
                v.as_array()
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("neo4j_invalid_response"))
            })
            .collect()
    }
    pub async fn ensure_schema(&self) -> Result<()> {
        if self.ready.load(Ordering::Acquire) {
            return Ok(());
        }
        for query in [
            "CREATE CONSTRAINT oie_record_v1 IF NOT EXISTS FOR (n:OIERecord) REQUIRE (n.namespace,n.id) IS UNIQUE",
            "CREATE CONSTRAINT oie_link_v1 IF NOT EXISTS FOR ()-[r:OIE_LINK]-() REQUIRE (r.namespace,r.id) IS UNIQUE",
            "CREATE CONSTRAINT oie_projection_v1 IF NOT EXISTS FOR (n:OIEProjection) REQUIRE n.namespace IS UNIQUE",
            "CREATE INDEX oie_kind_v1 IF NOT EXISTS FOR (n:OIERecord) ON (n.namespace,n.kind)",
        ] {
            self.query(query, json!({})).await?;
        }
        self.ready.store(true, Ordering::Release);
        Ok(())
    }
    pub async fn apply(&self, namespace: Uuid, owner: &str, batch: &GraphBatch) -> Result<()> {
        self.ensure_schema().await?;
        let (nodes, edges) = batch.wire()?;
        let result=self.query(APPLY,json!({"namespace":namespace.to_string(),"owner":owner,"nodes":nodes,"edges":edges})).await?;
        ensure!(
            result
                .first()
                .is_some_and(|r| r.first().and_then(Value::as_u64)
                    == Some(batch.nodes.len() as u64)
                    && r.get(1).and_then(Value::as_u64) == Some(batch.edges.len() as u64)),
            "graph batch has missing endpoint records"
        );
        Ok(())
    }
    pub async fn counts(&self, namespace: Uuid) -> Result<(u64, u64)> {
        let rows=self.query("CALL { MATCH (n:OIERecord {namespace:$namespace}) RETURN count(n) AS nodes } CALL { MATCH ()-[r:OIE_LINK {namespace:$namespace}]->() RETURN count(r) AS edges } RETURN nodes,edges",json!({"namespace":namespace.to_string()})).await?;
        let row = rows
            .first()
            .ok_or_else(|| anyhow::anyhow!("graph count missing"))?;
        Ok((
            row[0]
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("invalid node count"))?,
            row[1]
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("invalid edge count"))?,
        ))
    }
    pub async fn storage_summary(&self, namespace: Uuid) -> Result<Value> {
        let nodes=self.query("MATCH (n:OIERecord {namespace:$namespace}) RETURN n.kind,count(n),sum(size(n.payload_json)) ORDER BY n.kind",json!({"namespace":namespace.to_string()})).await?;
        let edges=self.query("MATCH ()-[r:OIE_LINK {namespace:$namespace}]->() RETURN r.kind,count(r),sum(size(r.payload_json)) ORDER BY r.kind",json!({"namespace":namespace.to_string()})).await?;
        Ok(
            json!({"columns":["kind","records","json_payload_characters"],"nodes":nodes,"edges":edges,"semantics":"Logical serialized characters, not allocated Neo4j disk bytes; disk must be measured by the operator."}),
        )
    }
    pub async fn fingerprint(&self, namespace: Uuid) -> Result<GraphFingerprint> {
        let mut output = GraphFingerprint {
            nodes: 0,
            edges: 0,
            node_sha256: String::new(),
            edge_sha256: String::new(),
        };
        for edge in [false, true] {
            let statement = if edge {
                "MATCH (a)-[r:OIE_LINK {namespace:$namespace}]->(b) WHERE r.id>$cursor RETURN r.id,r.payload_sha256,r.payload_json,r.kind,r.known_at_us,r.schema_version,a.id,b.id ORDER BY r.id LIMIT $limit"
            } else {
                "MATCH (n:OIERecord {namespace:$namespace}) WHERE n.id>$cursor RETURN n.id,n.payload_sha256,n.payload_json,n.kind,n.known_at_us,n.schema_version ORDER BY n.id LIMIT $limit"
            };
            let mut cursor = String::new();
            let mut digest = Sha256::new();
            let mut count = 0;
            loop {
                let rows = self
                    .query(
                        statement,
                        json!({"namespace":namespace.to_string(),"cursor":cursor,"limit":500}),
                    )
                    .await?;
                if rows.is_empty() {
                    break;
                }
                for row in rows {
                    ensure!(
                        row.len() == if edge { 8 } else { 6 },
                        "invalid graph fingerprint row"
                    );
                    let id = row[0]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("invalid graph identifier"))?;
                    let hash = row[1]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("invalid graph fingerprint"))?;
                    let payload = row[2]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("invalid graph payload"))?;
                    ensure!(
                        crate::normalize::sha256(payload.as_bytes()) == hash,
                        "projected payload hash mismatch"
                    );
                    let value: Value = serde_json::from_str(payload)?;
                    ensure!(
                        value[0] == GRAPH_SCHEMA_VERSION
                            && row[5] == GRAPH_SCHEMA_VERSION
                            && value[1]["id"] == id
                            && value[1]["kind"] == row[3]
                            && value[1]["known_at_us"] == row[4],
                        "projected metadata mismatch"
                    );
                    if edge {
                        ensure!(
                            value[1]["from"] == row[6] && value[1]["to"] == row[7],
                            "projected endpoint mismatch"
                        );
                    }
                    digest.update(id.as_bytes());
                    digest.update(b":");
                    digest.update(hash.as_bytes());
                    digest.update(b"\n");
                    cursor = id.to_owned();
                    count += 1;
                }
            }
            let hash = format!("{:x}", digest.finalize());
            if edge {
                output.edges = count;
                output.edge_sha256 = hash;
            } else {
                output.nodes = count;
                output.node_sha256 = hash;
            }
        }
        Ok(output)
    }
    pub async fn traverse(
        &self,
        namespace: Uuid,
        root: &str,
        depth: u8,
        limit: usize,
        as_of: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<Value> {
        ensure!(
            (1..=3).contains(&depth)
                && (1..=100).contains(&limit)
                && !root.is_empty()
                && root.len() <= 256,
            "invalid traversal depth/limit/root"
        );
        let started = Instant::now();
        let rows=self.query("MATCH (n:OIERecord {namespace:$namespace,id:$id}) WHERE $as_of IS NULL OR n.known_at_us<=$as_of RETURN n.payload_json",json!({"namespace":namespace.to_string(),"id":root,"as_of":as_of.map(|t|t.timestamp_micros())})).await?;
        let Some(row) = rows.first() else {
            return Ok(json!({"nodes":[],"edges":[],"paths":[],"truncated":false}));
        };
        let (version, node): (i32, GraphNode) = serde_json::from_str(
            row[0]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid graph node"))?,
        )?;
        ensure!(
            version == GRAPH_SCHEMA_VERSION,
            "unsupported projected schema"
        );
        let mut nodes = BTreeMap::from([(root.to_owned(), node)]);
        let mut edges = BTreeMap::new();
        let mut paths = BTreeMap::from([(root.to_owned(), vec![root.to_owned()])]);
        let mut visited = BTreeSet::from([root.to_owned()]);
        let mut frontier = vec![root.to_owned()];
        let mut truncated = false;
        for _ in 0..depth {
            if frontier.is_empty() || nodes.len() >= limit {
                truncated |= !frontier.is_empty();
                break;
            }
            ensure!(
                started.elapsed() < Duration::from_secs(3),
                "graph traversal total budget exceeded"
            );
            let rows=tokio::time::timeout(Duration::from_secs(3).saturating_sub(started.elapsed()),self.query(ADJACENT,json!({"namespace":namespace.to_string(),"frontier":frontier,"as_of":as_of.map(|t|t.timestamp_micros()),"fanout":20,"limit":200}))).await.map_err(|_|anyhow::anyhow!("graph traversal deadline exceeded"))??;
            // shortcut: per-parent fanout may hide more neighbors; flag possible truncation.
            truncated |= rows.len() >= 20;
            let mut next = vec![];
            for row in rows {
                let (v, edge): (i32, GraphEdge) = serde_json::from_str(
                    row[0]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("invalid graph edge"))?,
                )?;
                let (w, node): (i32, GraphNode) = serde_json::from_str(
                    row[1]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("invalid graph node"))?,
                )?;
                ensure!(
                    v == GRAPH_SCHEMA_VERSION && w == v,
                    "unsupported projected schema"
                );
                if !nodes.contains_key(&node.id) && nodes.len() >= limit {
                    truncated = true;
                    continue;
                }
                if visited.insert(node.id.clone()) {
                    let parent = if edge.from == node.id {
                        &edge.to
                    } else {
                        &edge.from
                    };
                    let mut path = paths
                        .get(parent)
                        .cloned()
                        .unwrap_or_else(|| vec![root.to_owned()]);
                    path.push(node.id.clone());
                    paths.insert(node.id.clone(), path);
                    next.push(node.id.clone());
                }
                nodes.insert(node.id.clone(), node);
                if edges.len() < 200 {
                    edges.insert(edge.id.clone(), edge);
                } else {
                    truncated = true;
                }
            }
            frontier = next;
        }
        Ok(
            json!({"nodes":nodes.into_values().collect::<Vec<_>>(),"edges":edges.into_values().collect::<Vec<_>>(),"paths":paths.into_values().collect::<Vec<_>>(),"truncated":truncated,"bounds":{"depth":depth,"nodes":limit,"edges":200,"per_node_fanout":20,"client_deadline_secs":3},"semantics":"bounded evidence/candidate neighborhood; not unconditional factual relationships"}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graph_credentials_cannot_be_sent_to_remote_or_url_embedded_destinations() {
        assert!(Neo4jClient::new("http://example.com:7474", "user", "secret", "neo4j").is_err());
        assert!(
            Neo4jClient::new(
                "http://user:secret@127.0.0.1:7474",
                "user",
                "secret",
                "neo4j"
            )
            .is_err()
        );
        assert!(Neo4jClient::new("http://127.0.0.1:7474", "user", "secret", "../other").is_err());
    }
}
