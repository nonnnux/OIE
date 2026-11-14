use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{MatchedPath, Path, Query, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    access::{ApiAccess, Role},
    graph_read::{GraphQuery, ReadKind},
    model::SearchQuery,
    neo4j::Neo4jClient,
    storage::Repository,
};

struct ApiContext {
    repository: Arc<dyn Repository>,
    access: ApiAccess,
    graph: Option<Neo4jClient>,
    namespace: Option<Uuid>,
}
type ApiState = Arc<ApiContext>;

struct ApiError(StatusCode, &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

fn database_error(_: anyhow::Error) -> ApiError {
    tracing::error!(
        error_code = "database_unavailable",
        "API database operation failed"
    );
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "database_unavailable")
}

async fn health(State(repository): State<ApiState>) -> Result<Json<serde_json::Value>, ApiError> {
    repository
        .repository
        .health()
        .await
        .map_err(database_error)?;
    Ok(Json(json!({"status": "ok"})))
}

async fn sources(
    State(repository): State<ApiState>,
    axum::Extension(role): axum::Extension<Role>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let sources = repository
        .repository
        .list_sources()
        .await
        .map_err(database_error)?;
    let sources = if role == Role::Public {
        sources.into_iter().map(|source|json!({"id":source["id"],"name":source["name"],"category":source.get("category").cloned().unwrap_or(json!("uncategorized"))})).collect()
    } else {
        sources
    };
    Ok(Json(json!({"sources": sources})))
}

async fn metrics(State(repository): State<ApiState>) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(
        repository
            .repository
            .metrics()
            .await
            .map_err(database_error)?,
    ))
}

async fn integrity(State(context): State<ApiState>) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(
        context
            .repository
            .integrity()
            .await
            .map_err(database_error)?,
    ))
}
async fn retention(State(context): State<ApiState>) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(
        context
            .repository
            .retention()
            .await
            .map_err(database_error)?,
    ))
}

fn graph_kind(path: &str) -> ReadKind {
    match path {
        "/graph/entities" => ReadKind::Entities,
        "/graph/entities/{id}" => ReadKind::Entity,
        "/graph/claims" => ReadKind::Claims,
        "/graph/claims/{id}" => ReadKind::Claim,
        "/graph/evidence/{id}" => ReadKind::Evidence,
        "/graph/observations/{id}" => ReadKind::Observation,
        "/graph/claims/{id}/contradictions" => ReadKind::Contradictions,
        _ => ReadKind::Changes,
    }
}
fn validate_graph(query: &GraphQuery) -> Result<(), ApiError> {
    query
        .validate()
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_graph_query"))
}
async fn graph_list(
    State(context): State<ApiState>,
    path: MatchedPath,
    Query(query): Query<GraphQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_graph(&query)?;
    if path.as_str() == "/graph/changes" && (query.from.is_none() || query.to.is_none()) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "change_window_required"));
    }
    Ok(Json(
        context
            .repository
            .graph_read(graph_kind(path.as_str()), None, &query)
            .await
            .map_err(database_error)?,
    ))
}
async fn graph_detail(
    State(context): State<ApiState>,
    path: MatchedPath,
    Path(id): Path<String>,
    Query(query): Query<GraphQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_graph(&query)?;
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_graph_id"));
    }
    if matches!(
        path.as_str(),
        "/graph/evidence/{id}" | "/graph/observations/{id}"
    ) && Uuid::parse_str(&id).is_err()
    {
        return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_graph_id"));
    }
    Ok(Json(
        context
            .repository
            .graph_read(graph_kind(path.as_str()), Some(&id), &query)
            .await
            .map_err(database_error)?,
    ))
}
async fn projection_health(
    State(context): State<ApiState>,
    Query(query): Query<GraphQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_graph(&query)?;
    let ns = query.namespace.or(context.namespace).ok_or(ApiError(
        StatusCode::BAD_REQUEST,
        "graph_namespace_required",
    ))?;
    let mut health = context
        .repository
        .projection_health(ns)
        .await
        .map_err(database_error)?;
    if let Some(client) = &context.graph {
        match client.counts(ns).await {
            Ok((nodes, edges)) => {
                health["neo4j"] = json!({"available":true,"nodes":nodes,"edges":edges,"counts_match_checkpoint":health["expected_nodes"]==nodes && health["expected_edges"]==edges});
            }
            Err(_) => health["neo4j"] = json!({"available":false}),
        }
    } else {
        health["neo4j"] = json!({"available":false,"configured":false});
    }
    Ok(Json(health))
}
async fn neighborhood(
    State(context): State<ApiState>,
    Path(id): Path<String>,
    Query(query): Query<GraphQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_graph(&query)?;
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_graph_id"));
    }
    let ns = query.namespace.or(context.namespace).ok_or(ApiError(
        StatusCode::BAD_REQUEST,
        "graph_namespace_required",
    ))?;
    let health = context
        .repository
        .projection_health(ns)
        .await
        .map_err(database_error)?;
    if health["owner_matches"] != true {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "graph_namespace_owner_mismatch",
        ));
    }
    let client = context.graph.as_ref().ok_or(ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "graph_unavailable",
    ))?;
    let result = client
        .traverse(
            ns,
            &id,
            query.depth.unwrap_or(2),
            query.limit.unwrap_or(20) as usize,
            query.as_of,
        )
        .await
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "graph_unavailable"))?;
    Ok(Json(
        json!({"graph":result,"projection":{"namespace":ns,"pending_events":health["pending_events"],"last_success_at":health["last_success_at"]}}),
    ))
}

async fn authorization(
    State(context): State<ApiState>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let required = if matches!(path, "/healthz" | "/sources") {
        Role::Public
    } else if matches!(
        path,
        "/metrics"
            | "/integrity"
            | "/retention"
            | "/projection/health"
            | "/discovery/metrics"
            | "/evaluation/metrics"
    ) {
        Role::Admin
    } else {
        Role::Reader
    };
    let role=match context.access.authorize(request.headers(),required){Ok(role)=>role,Err(code)=>return (code,Json(json!({"error":if code==StatusCode::FORBIDDEN{"forbidden"}else{"authentication_required"}}))).into_response()};
    if role != Role::Public {
        let route = request
            .extensions()
            .get::<MatchedPath>()
            .map_or("unmatched", MatchedPath::as_str);
        if context.repository.audit(role.name(), route).await.is_err() {
            return database_error(anyhow::anyhow!("audit unavailable")).into_response();
        }
    }
    request.extensions_mut().insert(role);
    next.run(request).await
}

async fn semantic_list(
    State(context): State<ApiState>,
    path: MatchedPath,
    Query(query): Query<crate::semantic::read::Query>,
) -> Result<Json<serde_json::Value>, ApiError> {
    semantic_result(
        &context,
        path.as_str().split('/').nth(2).unwrap(),
        None,
        &query,
    )
    .await
}

async fn discovery_list(
    State(context): State<ApiState>,
    path: MatchedPath,
    Query(query): Query<crate::discovery::store::Query>,
) -> Result<Json<serde_json::Value>, ApiError> {
    query
        .validate()
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_discovery_query"))?;
    Ok(Json(
        context
            .repository
            .discovery_read(path.as_str().split('/').nth(2).unwrap(), &query)
            .await
            .map_err(database_error)?,
    ))
}
async fn evaluation_list(
    State(context): State<ApiState>,
    path: MatchedPath,
    Query(query): Query<crate::evaluation::Query>,
) -> Result<Json<serde_json::Value>, ApiError> {
    query
        .validate()
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_evaluation_query"))?;
    if path.as_str() == "/evaluation/metrics" && query.corpus_id.is_none() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "corpus_id_required"));
    }
    Ok(Json(
        context
            .repository
            .evaluation_read(path.as_str().split('/').nth(2).unwrap(), &query)
            .await
            .map_err(database_error)?,
    ))
}
async fn semantic_detail(
    State(context): State<ApiState>,
    path: MatchedPath,
    Path(id): Path<String>,
    Query(query): Query<crate::semantic::read::Query>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "invalid_semantic_id"));
    }
    semantic_result(
        &context,
        path.as_str().split('/').nth(2).unwrap(),
        Some(&id),
        &query,
    )
    .await
}
async fn semantic_result(
    context: &ApiContext,
    resource: &str,
    id: Option<&str>,
    query: &crate::semantic::read::Query,
) -> Result<Json<serde_json::Value>, ApiError> {
    query
        .validate(resource)
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_semantic_query"))?;
    Ok(Json(
        context
            .repository
            .semantic_read(resource, id, query)
            .await
            .map_err(database_error)?,
    ))
}

async fn search(
    State(repository): State<ApiState>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    query
        .validate()
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_query"))?;
    let documents = repository
        .repository
        .search(&query)
        .await
        .map_err(database_error)?;
    Ok(Json(
        json!({"documents": documents, "limit": query.limit.unwrap_or(20), "offset": query.offset.unwrap_or(0), "provenance_limit": 20}),
    ))
}

async fn document(
    State(repository): State<ApiState>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let document = repository
        .repository
        .get_document(id)
        .await
        .map_err(database_error)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "document_not_found"))?;
    Ok(Json(json!({"document": document, "provenance_limit": 20})))
}

async fn request_log(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("unmatched", MatchedPath::as_str)
        .to_owned();
    let start = std::time::Instant::now();
    let response = next.run(request).await;
    tracing::info!(%method, route, status = response.status().as_u16(), elapsed_ms = start.elapsed().as_millis() as u64, "API request");
    response
}

pub fn router(repository: Arc<dyn Repository>) -> Router {
    router_with_access(repository, ApiAccess::default())
}

fn build_router(repository: ApiState) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route("/sources", get(sources))
        .route("/metrics", get(metrics))
        .route("/integrity", get(integrity))
        .route("/retention", get(retention))
        .route("/projection/health", get(projection_health))
        .route("/graph/entities", get(graph_list))
        .route("/graph/entities/{id}", get(graph_detail))
        .route("/graph/claims", get(graph_list))
        .route("/graph/claims/{id}", get(graph_detail))
        .route("/graph/evidence/{id}", get(graph_detail))
        .route("/graph/observations/{id}", get(graph_detail))
        .route("/graph/claims/{id}/contradictions", get(graph_detail))
        .route("/graph/changes", get(graph_list))
        .route("/graph/neighborhood/{id}", get(neighborhood))
        .route("/semantic/runs", get(semantic_list))
        .route("/discovery/candidates", get(discovery_list))
        .route("/discovery/jobs", get(discovery_list))
        .route("/discovery/reviews", get(discovery_list))
        .route("/discovery/provenance", get(discovery_list))
        .route("/discovery/metrics", get(discovery_list))
        .route("/evaluation/corpora", get(evaluation_list))
        .route("/evaluation/samples", get(evaluation_list))
        .route("/evaluation/metrics", get(evaluation_list))
        .route("/semantic/runs/{id}", get(semantic_detail))
        .route("/semantic/mentions", get(semantic_list))
        .route("/semantic/mentions/{id}", get(semantic_detail))
        .route("/semantic/candidates", get(semantic_list))
        .route("/semantic/entities", get(semantic_list))
        .route("/semantic/entities/{id}", get(semantic_detail))
        .route("/semantic/claims", get(semantic_list))
        .route("/semantic/claims/{id}", get(semantic_detail))
        .route("/semantic/correlations", get(semantic_list))
        .route("/semantic/resolutions", get(semantic_list))
        .route("/semantic/identity-history", get(semantic_list))
        .route("/semantic/lineage", get(semantic_list))
        .route("/semantic/versions", get(semantic_list))
        .route("/semantic/verifications", get(semantic_list))
        .route("/semantic/revisions", get(semantic_list))
        .route("/documents", get(search))
        .route("/documents/{id}", get(document))
        .layer(middleware::from_fn_with_state(
            repository.clone(),
            authorization,
        ))
        .layer(middleware::from_fn(request_log))
        .with_state(repository)
}

pub fn router_with_access(repository: Arc<dyn Repository>, access: ApiAccess) -> Router {
    router_with_graph(repository, access, None, None)
}
pub fn router_with_graph(
    repository: Arc<dyn Repository>,
    access: ApiAccess,
    graph: Option<Neo4jClient>,
    namespace: Option<Uuid>,
) -> Router {
    build_router(Arc::new(ApiContext {
        repository,
        access,
        graph,
        namespace,
    }))
}
