use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use oie::{
    access::ApiAccess,
    api,
    backup::{self, PgTools},
    collector::HttpCollector,
    config::Registry,
    knowledge,
    neo4j::Neo4jClient,
    pipeline::ingest,
    projection, resilience, scheduler, semantic,
    storage::{PgRepository, Repository},
};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(version, about = "OIE public-source ingestion and read-only search")]
struct Cli {
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    ResearchFingerprint {
        #[arg(long)]
        config: PathBuf,
    },
    /// Candidate-only CPU research extractor; does not replace the frozen baseline.
    SemanticGeneralExtract {
        #[arg(long)]
        evidence: uuid::Uuid,
        #[arg(long)]
        config: PathBuf,
    },
    EvaluationSample {
        #[arg(long)]
        input: PathBuf,
    },
    EvaluationPredict {
        #[arg(long)]
        corpus: String,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = "full")]
        mode: String,
        #[arg(long)]
        baseline: bool,
    },
    EvaluationReview {
        #[arg(long)]
        input: PathBuf,
    },
    EvaluationExport {
        #[arg(long)]
        corpus: String,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        include_material: bool,
        #[arg(long)]
        unblind: bool,
    },
    DiscoverySeed {
        #[arg(long)]
        input: PathBuf,
    },
    DiscoveryWorker {
        #[arg(long)]
        once: bool,
        #[arg(long)]
        fixture: bool,
    },
    DiscoveryReview {
        #[arg(long)]
        input: PathBuf,
    },
    DiscoveryExport {
        #[arg(long)]
        candidate: String,
        #[arg(long)]
        collector: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    DiscoveryCharacterize {
        #[arg(long)]
        candidate: String,
        #[arg(long)]
        config: PathBuf,
    },
    /// Confirm committed semantic records after an interrupted publication step.
    SemanticPublish {
        #[arg(long, default_value_t = 100)]
        limit: i64,
    },
    /// Extract quarantined, evidence-bounded semantic candidates; never auto-resolves identities.
    SemanticExtract {
        #[arg(long)]
        evidence: uuid::Uuid,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        supersedes: Option<String>,
        #[arg(long, default_value = "initial")]
        reason: String,
    },
    /// Apply an explicit run/resolution/identity/lineage/correlation review through DB authorization.
    SemanticReview {
        #[arg(long)]
        input: PathBuf,
    },
    /// Compare claims from two observed interpretations; outputs remain unverified hypotheses.
    SemanticCorrelate {
        #[arg(long)]
        left: String,
        #[arg(long)]
        right: String,
    },
    /// Import reviewed, evidence-anchored claim annotations atomically; no automatic NLP.
    KnowledgeImport {
        #[arg(long)]
        input: PathBuf,
    },
    /// Create a fresh isolated graph namespace; does not touch existing graph data.
    GraphTarget {
        #[arg(long)]
        label: String,
    },
    /// Project pending outbox events or replay an interrupted batch using persisted receipts.
    GraphProject {
        #[arg(long)]
        namespace: uuid::Uuid,
        #[arg(long)]
        once: bool,
    },
    /// Compare PostgreSQL projection manifests with Neo4j identifiers and payload hashes.
    GraphVerify {
        #[arg(long)]
        namespace: uuid::Uuid,
    },
    /// Reconstruct in a fresh namespace, preserve every older graph, and verify its fingerprint.
    GraphRebuild {
        #[arg(long)]
        label: String,
    },
    /// Validate a reviewed source registry without accessing sources or a database.
    Validate {
        #[arg(long, default_value = "config/sources.example.toml")]
        config: PathBuf,
    },
    /// Apply embedded, forward-only PostgreSQL migrations.
    Migrate,
    /// Read-only evidence, hash and migration diagnostics. Never repairs records.
    Integrity,
    /// Simulate retention; never deletes or redacts any data.
    Retention,
    /// Apply reviewed retention/redistribution metadata through database authorization.
    RetentionApply {
        #[arg(long)]
        config: PathBuf,
    },
    /// Add a preservation override; no release/deletion command exists.
    Preserve {
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        until: Option<chrono::DateTime<chrono::Utc>>,
    },
    /// Create a private, consistent pg_dump archive in a new directory.
    Backup {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        pg_container: Option<String>,
        #[arg(long, default_value = "podman")]
        container_engine: String,
    },
    /// Restore only to a fresh isolated oie_restore_* database, then verify/migrate it.
    Restore {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        target_database: String,
        #[arg(long)]
        pg_container: Option<String>,
        #[arg(long, default_value = "podman")]
        container_engine: String,
    },
    /// Collect each enabled source once; failures produce a nonzero exit status.
    Ingest {
        #[arg(long, default_value = "config/sources.example.toml")]
        config: PathBuf,
        #[arg(long)]
        source: Option<String>,
    },
    /// Serve GET-only document search and source metadata.
    Serve {
        #[arg(long, default_value = "127.0.0.1:3000")]
        listen: SocketAddr,
    },
    /// Explicitly run persisted recurring collection; one worker processes one job at a time.
    Worker {
        #[arg(long, default_value = "config/sources.example.toml")]
        config: PathBuf,
        #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u64).range(1..=60000))]
        poll_ms: u64,
    },
    /// Opt-in one-shot validation of reviewed public integrations, without enabling schedules.
    LiveSmoke {
        #[arg(long, default_value = "config/sources.live.toml")]
        config: PathBuf,
        #[arg(long, required = true)]
        allow_live: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("oie=info")),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    if let Command::Serve { listen } = &cli.command {
        ensure!(
            listen.ip().is_loopback(),
            "unauthenticated API must bind to a loopback address"
        );
    }
    if let Command::ResearchFingerprint { config } = &cli.command {
        let cfg: semantic::Config = read_semantic_json(config)?;
        cfg.validate()?;
        println!(
            "{}",
            serde_json::json!({"kernel_sha256":oie::semantic_general::kernel_fingerprint(),"config_sha256":cfg.fingerprint()?,"version":oie::semantic_general::VERSION})
        );
        return Ok(());
    }
    if let Command::Validate { config } = &cli.command {
        let registry = Registry::load(config)?;
        println!(
            "{}",
            serde_json::json!({"valid": true, "sources": registry.sources.len(), "enabled": registry.sources.iter().filter(|s| s.enabled).count()})
        );
        return Ok(());
    }
    let database_url = cli
        .database_url
        .context("set DATABASE_URL or --database-url")?;
    let repository = PgRepository::connect(&database_url).await?;
    match cli.command {
        Command::SemanticGeneralExtract { evidence, config } => {
            let cfg: semantic::Config = read_semantic_json(&config)?;
            let id = oie::semantic_general::interpret(
                &repository.pool_for_operations(),
                evidence,
                &cfg,
                oie::semantic_general::Mode::Full,
            )
            .await?;
            println!(
                "{}",
                serde_json::json!({"run_id":id,"automatic_promotion":false})
            );
        }
        Command::EvaluationSample { input } => {
            let spec: oie::evaluation::SamplingSpec = read_semantic_json(&input)?;
            println!(
                "{}",
                serde_json::json!({"corpus_id":oie::evaluation::sample(&repository.pool_for_operations(),&spec).await?})
            );
        }
        Command::EvaluationPredict {
            corpus,
            config,
            mode,
            baseline,
        } => {
            let cfg: semantic::Config = read_semantic_json(&config)?;
            let mode: oie::semantic_general::Mode = serde_json::from_value(serde_json::json!(mode))
                .context("invalid research ablation")?;
            println!(
                "{}",
                oie::evaluation::predict(
                    &repository.pool_for_operations(),
                    &corpus,
                    &cfg,
                    mode,
                    baseline
                )
                .await?
            );
        }
        Command::EvaluationReview { input } => {
            let value: oie::evaluation::Review = read_semantic_json(&input)?;
            println!(
                "{}",
                oie::evaluation::review(&repository.pool_for_operations(), &value).await?
            );
        }
        Command::EvaluationExport {
            corpus,
            output,
            include_material,
            unblind,
        } => {
            let value = oie::evaluation::export_package(
                &repository.pool_for_operations(),
                &corpus,
                include_material,
                unblind,
            )
            .await?;
            write_new(&output, &serde_json::to_vec_pretty(&value)?)?;
            println!(
                "{}",
                serde_json::json!({"written":true,"material_included":include_material})
            );
        }
        Command::DiscoverySeed { input } => {
            let policy: oie::discovery::Scope = read_semantic_json(&input)?;
            println!(
                "{}",
                serde_json::json!({"scope_id":oie::discovery::store::seed(&repository.pool_for_operations(),&policy).await?,"sources_activated":0})
            );
        }
        Command::DiscoveryWorker { once, fixture } => {
            let http = HttpCollector::new(
                "OIE/0.1 discovery",
                oie::config::HttpSettings {
                    allow_loopback_fixtures: fixture,
                    ..Default::default()
                },
            )?;
            loop {
                let work =
                    oie::discovery::worker::once(&repository.pool_for_operations(), &http).await?;
                if once {
                    break;
                }
                if !work {
                    tokio::select! {_=tokio::signal::ctrl_c()=>break, _=tokio::time::sleep(std::time::Duration::from_secs(2))=>{}}
                }
            }
        }
        Command::DiscoveryReview { input } => {
            let value: oie::discovery::store::Review = read_semantic_json(&input)?;
            println!(
                "{}",
                serde_json::json!({"review_id":oie::discovery::store::review(&repository.pool_for_operations(),&value).await?,"activation":false})
            );
        }
        Command::DiscoveryExport {
            candidate,
            collector,
            output,
        } => {
            let collector: oie::config::CollectorConfig = read_semantic_json(&collector)?;
            let registry = oie::discovery::store::export_disabled(
                &repository.pool_for_operations(),
                &candidate,
                collector,
            )
            .await?;
            write_new(&output, toml::to_string_pretty(&registry)?.as_bytes())?;
            println!(
                "{}",
                serde_json::json!({"written":true,"enabled":false,"scheduled":false})
            );
        }
        Command::DiscoveryCharacterize { candidate, config } => {
            let cfg: semantic::Config = read_semantic_json(&config)?;
            println!(
                "{}",
                oie::discovery::store::characterize(
                    &repository.pool_for_operations(),
                    &candidate,
                    &cfg
                )
                .await?
            );
        }
        Command::SemanticPublish { limit } => println!(
            "{}",
            serde_json::json!({"confirmed":semantic::store::confirm_pending(&repository.pool_for_operations(),limit).await?})
        ),
        Command::SemanticExtract {
            evidence,
            config,
            supersedes,
            reason,
        } => {
            let config: semantic::Config = read_semantic_json(&config)?;
            let id = semantic::store::interpret(
                &repository.pool_for_operations(),
                evidence,
                &config,
                &semantic::extract::RuleExtractor,
                supersedes.as_deref(),
                &reason,
            )
            .await?;
            println!(
                "{}",
                serde_json::json!({"run_id":id,"automatic_identity_promotion_enabled":false,"review_status":"pending"})
            );
        }
        Command::SemanticReview { input } => {
            let review: semantic::store::Review = read_semantic_json(&input)?;
            println!(
                "{}",
                serde_json::json!({"review_id":semantic::store::review(&repository.pool_for_operations(),&review).await?,"automatic":false})
            );
        }
        Command::SemanticCorrelate { left, right } => {
            println!(
                "{}",
                serde_json::json!({"correlation_ids":semantic::store::correlate_runs(&repository.pool_for_operations(),&left,&right).await?,"truth_decision":false})
            );
        }
        Command::KnowledgeImport { input } => {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(input)?
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= 4 * 1024 * 1024,
                "annotation file exceeds 4 MiB"
            );
            let data: knowledge::KnowledgeImport = serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("invalid annotation JSON"))?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &knowledge::import(&repository.pool_for_operations(), &data).await?
                )?
            );
        }
        Command::GraphTarget { label } => {
            println!(
                "{}",
                serde_json::json!({"namespace":projection::create_target(&repository.pool_for_operations(),&label).await?})
            );
        }
        Command::GraphVerify { namespace } => {
            let client = Neo4jClient::from_env()?
                .context("configure NEO4J_PASSWORD for graph operations")?;
            let report =
                projection::verify(&repository.pool_for_operations(), &client, namespace).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            ensure!(
                report["ok"] == true,
                "graph projection incomplete or inconsistent; preserve it and rebuild in a new namespace"
            );
        }
        Command::GraphRebuild { label } => {
            let client = Neo4jClient::from_env()?
                .context("configure NEO4J_PASSWORD for graph operations")?;
            let pool = repository.pool_for_operations();
            let ns = projection::create_target(&pool, &label).await?;
            tracing::info!(namespace=%ns,"fresh graph reconstruction namespace created");
            let (_sender, receiver) = tokio::sync::watch::channel(false);
            projection::worker(pool.clone(), client.clone(), ns, true, receiver).await?;
            let report = projection::verify(&pool, &client, ns).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            ensure!(
                report["ok"] == true,
                "graph reconstruction did not reach a consistent checkpoint"
            );
        }
        Command::GraphProject { namespace, once } => {
            let client = Neo4jClient::from_env()?
                .context("configure NEO4J_PASSWORD for graph operations")?;
            let (sender, receiver) = tokio::sync::watch::channel(false);
            let signal = tokio::spawn(async move {
                shutdown().await;
                let _ = sender.send(true);
            });
            let result = projection::worker(
                repository.pool_for_operations(),
                client,
                namespace,
                once,
                receiver,
            )
            .await;
            signal.abort();
            result?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &projection::health(&repository.pool_for_operations(), namespace).await?
                )?
            );
        }
        Command::Validate { .. } | Command::ResearchFingerprint { .. } => unreachable!(),
        Command::Migrate => repository.migrate().await?,
        Command::Integrity => {
            let result = repository.integrity().await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            ensure!(
                result["ok"] == true,
                "integrity/migration check requires review"
            );
        }
        Command::Retention => {
            repository
                .audit("local_database_operator", "retention_dry_run")
                .await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&repository.retention().await?)?
            );
        }
        Command::RetentionApply { config } => {
            let text = std::fs::read_to_string(config)?;
            let config: resilience::RetentionConfig = toml::from_str(&text)
                .map_err(|_| anyhow::anyhow!("invalid retention policy TOML"))?;
            resilience::apply_policy(&repository.pool_for_operations(), &config).await?;
            println!(
                "{}",
                serde_json::json!({"policy_applied":true,"deletion_enabled":false})
            );
        }
        Command::Preserve {
            source,
            reason,
            until,
        } => {
            let id = resilience::preserve(
                &repository.pool_for_operations(),
                source.as_deref(),
                &reason,
                until,
            )
            .await?;
            println!("{}", serde_json::json!({"preservation_hold":id}));
        }
        Command::Backup {
            directory,
            pg_container,
            container_engine,
        } => {
            let tools = PgTools::new(&database_url, pg_container, &container_engine)?;
            let manifest = backup::create(&repository, &tools, &directory).await?;
            println!("{}", serde_json::to_string_pretty(&manifest)?);
        }
        Command::Restore {
            directory,
            target_database,
            pg_container,
            container_engine,
        } => {
            let tools = PgTools::new(&database_url, pg_container, &container_engine)?;
            let result = backup::restore(
                &repository,
                &database_url,
                &tools,
                &directory,
                &target_database,
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::Ingest { config, source } => {
            let registry = Registry::load(&config)?;
            if let Some(id) = &source {
                ensure!(
                    registry.sources.iter().any(|s| s.id == *id && s.enabled),
                    "selected source does not exist or is disabled"
                );
            }
            for entry in &registry.sources {
                repository.register_source(entry).await?;
            }
            let http = HttpCollector::new(&registry.user_agent, registry.http)?;
            let mut failures = 0;
            for entry in registry
                .sources
                .iter()
                .filter(|s| s.enabled && source.as_ref().is_none_or(|id| *id == s.id))
            {
                match ingest(&repository, &http, entry).await {
                    Ok(stats) => println!(
                        "{}",
                        serde_json::json!({"source_id": entry.id, "stats": stats})
                    ),
                    Err(_) => failures += 1,
                }
            }
            ensure!(
                failures == 0,
                "{failures} source(s) failed; inspect structured logs and ingestion_runs"
            );
        }
        Command::Serve { listen } => {
            let listener = tokio::net::TcpListener::bind(listen).await?;
            tracing::info!(%listen, "read-only API listening");
            axum::serve(
                listener,
                api::router_with_graph(
                    Arc::new(repository),
                    ApiAccess::from_env()?,
                    Neo4jClient::from_env()?,
                    std::env::var("OIE_GRAPH_NAMESPACE")
                        .ok()
                        .map(|s| s.parse())
                        .transpose()
                        .context("invalid OIE_GRAPH_NAMESPACE")?,
                ),
            )
            .with_graceful_shutdown(shutdown())
            .await?;
        }
        Command::Worker { config, poll_ms } => {
            let registry = Registry::load(&config)?;
            let (sender, receiver) = tokio::sync::watch::channel(false);
            let signal = tokio::spawn(async move {
                shutdown().await;
                let _ = sender.send(true);
            });
            let result = scheduler::worker(
                Arc::new(repository),
                registry,
                std::time::Duration::from_millis(poll_ms),
                receiver,
            )
            .await;
            signal.abort();
            result?;
        }
        Command::LiveSmoke { config, allow_live } => {
            ensure!(allow_live, "explicit --allow-live is required");
            let mut registry = Registry::load(&config)?;
            ensure!(
                !registry.http.allow_loopback_fixtures,
                "live smoke cannot enable local fixture networking"
            );
            let http = HttpCollector::new(&registry.user_agent, registry.http)?;
            let mut failures = 0;
            for source in &mut registry.sources {
                ensure!(
                    source.policy.reviewed_at.is_some(),
                    "live sources need a dated access review"
                );
                source.enabled = true;
                match ingest(&repository, &http, source).await {
                    Ok(stats) => println!(
                        "{}",
                        serde_json::json!({"source_id":source.id,"stats":stats})
                    ),
                    Err(_) => failures += 1,
                }
            }
            ensure!(
                failures == 0,
                "{failures} live source(s) failed; inspect the audit records"
            );
        }
    }
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
}

fn read_semantic_json<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Result<T> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 4 * 1024 * 1024,
        "semantic input exceeds 4 MiB"
    );
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid semantic JSON input"))
}

fn write_new(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
