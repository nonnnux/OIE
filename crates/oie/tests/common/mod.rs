use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    response::Response,
};
use url::Url;

pub fn admin_token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}
pub fn app(repository: std::sync::Arc<dyn oie::storage::Repository>) -> axum::Router {
    oie::api::router_with_access(
        repository,
        oie::access::ApiAccess::new(None, Some(admin_token())).unwrap(),
    )
}

pub async fn database() -> anyhow::Result<(oie::storage::PgRepository, sqlx::PgPool)> {
    use anyhow::Context;
    use sqlx::{
        ConnectOptions,
        postgres::{PgConnectOptions, PgPoolOptions},
    };
    use std::str::FromStr;
    let url = std::env::var("TEST_DATABASE_URL")
        .context("set TEST_DATABASE_URL to a dedicated test database")?;
    let options = PgConnectOptions::from_str(&url)?.disable_statement_logging();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await?;
    let schema = format!("oie_test_{}", uuid::Uuid::new_v4().simple());
    sqlx::QueryBuilder::<sqlx::Postgres>::new("CREATE SCHEMA ")
        .push(&schema)
        .build()
        .execute(&admin)
        .await?;
    eprintln!("preserved integration schema: {schema}");
    admin.close().await;
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |connection, _| {
            let schema = schema.clone();
            Box::pin(async move {
                sqlx::query("SELECT set_config('search_path',$1,false)")
                    .bind(schema)
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await?;
    let repository = oie::storage::PgRepository::from_pool(pool.clone());
    repository.migrate().await?;
    repository.migrate().await?;
    Ok((repository, pool))
}

#[derive(Clone)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
    pub delay: Duration,
}

impl Reply {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
            headers: vec![],
            delay: Duration::ZERO,
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

#[derive(Clone)]
pub struct RequestRecord {
    pub path: String,
    pub user_agent: String,
}

#[derive(Default)]
struct FixtureState {
    routes: HashMap<String, Vec<Reply>>,
    counts: HashMap<String, usize>,
    requests: Vec<RequestRecord>,
}

pub struct FixtureServer {
    base: Url,
    state: Arc<Mutex<FixtureState>>,
    task: tokio::task::JoinHandle<()>,
}

async fn respond(State(state): State<Arc<Mutex<FixtureState>>>, request: Request) -> Response {
    let reply = {
        let mut state = state.lock().unwrap();
        let path = request.uri().path().to_owned();
        state.requests.push(RequestRecord {
            path: path.clone(),
            user_agent: request
                .headers()
                .get("user-agent")
                .and_then(|h| h.to_str().ok())
                .unwrap_or("")
                .to_owned(),
        });
        let count = state.counts.entry(path.clone()).or_default();
        let index = *count;
        *count += 1;
        state
            .routes
            .get(&path)
            .and_then(|replies| replies.get(index.min(replies.len().saturating_sub(1))))
            .cloned()
            .unwrap_or_else(|| Reply::new(404, "missing fixture"))
    };
    tokio::time::sleep(reply.delay).await;
    let mut response = Response::builder().status(reply.status);
    for (key, value) in reply.headers {
        response = response.header(key, value);
    }
    response.body(Body::from(reply.body)).unwrap()
}

impl FixtureServer {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let state = Arc::new(Mutex::new(FixtureState::default()));
        let app = Router::new().fallback(respond).with_state(state.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let server = Self { base, state, task };
        server.set(
            "/robots.txt",
            vec![Reply::new(
                200,
                include_bytes!("../fixtures/robots.txt").to_vec(),
            )],
        );
        server.set(
            "/rss.xml",
            vec![
                Reply::new(200, include_bytes!("../fixtures/rss.xml").to_vec())
                    .header("content-type", "application/rss+xml"),
            ],
        );
        server.set(
            "/api.json",
            vec![
                Reply::new(200, include_bytes!("../fixtures/api.json").to_vec())
                    .header("content-type", "application/json")
                    .header("set-cookie", "private=must-not-be-archived"),
            ],
        );
        server
    }

    pub fn url(&self, path: &str) -> Url {
        self.base.join(path).unwrap()
    }

    pub fn set(&self, path: &str, replies: Vec<Reply>) {
        let mut state = self.state.lock().unwrap();
        state.routes.insert(path.to_owned(), replies);
        state.counts.insert(path.to_owned(), 0);
    }

    pub fn hits(&self, path: &str) -> usize {
        *self.state.lock().unwrap().counts.get(path).unwrap_or(&0)
    }

    pub fn requests(&self) -> Vec<RequestRecord> {
        self.state.lock().unwrap().requests.clone()
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}
