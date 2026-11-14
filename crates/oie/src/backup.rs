use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    str::FromStr,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, postgres::PgConnectOptions};

use crate::{
    resilience::{self, EVIDENCE_TABLES, TableFingerprint},
    storage::{PgRepository, Repository},
};

#[derive(Clone)]
pub struct PgTools {
    engine: String,
    container: Option<String>,
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    database: String,
}

impl PgTools {
    pub fn new(url: &str, container: Option<String>, engine: &str) -> Result<Self> {
        ensure!(
            matches!(engine, "podman" | "docker"),
            "unsupported container engine"
        );
        if let Some(name) = &container {
            ensure!(
                !name.is_empty()
                    && !name.starts_with('-')
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
                "invalid PG container name"
            );
        }
        let options = PgConnectOptions::from_str(url)?;
        let parsed = url::Url::parse(url)?;
        ensure!(
            !parsed.query_pairs().any(|(key, _)| key == "options"),
            "backup tools require a whole-database URL without search_path options"
        );
        let password = parsed.password().map(|p| {
            url::form_urlencoded::parse(format!("p={}", p.replace('+', "%2B")).as_bytes())
                .next()
                .unwrap()
                .1
                .into_owned()
        });
        Ok(Self {
            engine: engine.into(),
            container,
            host: options.get_host().into(),
            port: options.get_port(),
            user: options.get_username().into(),
            password,
            database: options
                .get_database()
                .unwrap_or(options.get_username())
                .into(),
        })
    }

    fn command(&self, tool: &str, database: &str) -> Command {
        let mut command = if let Some(container) = &self.container {
            let mut c = Command::new(&self.engine);
            c.args([
                "exec",
                "-i",
                "--env",
                "PGPASSWORD",
                "--env",
                "PGHOST",
                "--env",
                "PGPORT",
                "--env",
                "PGUSER",
                "--env",
                "PGDATABASE",
                "--env",
                "PGAPPNAME",
            ])
            .arg(container)
            .arg(tool);
            c
        } else {
            Command::new(tool)
        };
        command
            .env_remove("DATABASE_URL")
            .env("PGCONNECT_TIMEOUT", "5")
            .env(
                "PGHOST",
                if self.container.is_some() {
                    "/var/run/postgresql"
                } else {
                    &self.host
                },
            )
            .env(
                "PGPORT",
                if self.container.is_some() {
                    5432
                } else {
                    self.port
                }
                .to_string(),
            )
            .env("PGUSER", &self.user)
            .env("PGDATABASE", database)
            .env("PGAPPNAME", "OIE-resilience");
        if let Some(password) = &self.password {
            command.env("PGPASSWORD", password);
        }
        command
    }

    fn capture(&self, tool: &str, args: &[&str]) -> Result<String> {
        let output = self
            .command(tool, &self.database)
            .args(args)
            .output()
            .context("cannot start PostgreSQL tool")?;
        ensure!(
            output.status.success(),
            "PostgreSQL tool failed; no credentials or raw diagnostics are printed"
        );
        ensure!(output.stdout.len() < 65536, "unexpected tool output size");
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }

    async fn verify(&self, pool: &PgPool) -> Result<i32> {
        let (identity,version):(String,i32)=sqlx::query_as("SELECT system_identifier::text,current_setting('server_version_num')::int FROM pg_control_system()")
            .fetch_one(pool).await.context("backup tooling needs access to pg_control_system() to verify its target instance")?;
        let tools = self.clone();
        let observed = tokio::task::spawn_blocking(move || -> Result<(String, String, String)> {
            Ok((
                tools.capture(
                    "psql",
                    &[
                        "-X",
                        "-qAt",
                        "-c",
                        "SELECT system_identifier::text FROM pg_control_system()",
                    ],
                )?,
                tools.capture("pg_dump", &["--version"])?,
                tools.capture("pg_restore", &["--version"])?,
            ))
        })
        .await??;
        ensure!(
            observed.0 == identity,
            "PG tools and application point at different database instances"
        );
        let major = version / 10000;
        for client in [&observed.1, &observed.2] {
            let client_major = client
                .split_whitespace()
                .nth(2)
                .and_then(|v| v.split('.').next())
                .and_then(|v| v.parse::<i32>().ok());
            ensure!(
                client_major == Some(major),
                "client/server PostgreSQL major versions must match"
            );
        }
        Ok(major)
    }

    async fn run(
        &self,
        tool: &str,
        database: &str,
        args: Vec<String>,
        input: Option<PathBuf>,
        output: PathBuf,
        errors: PathBuf,
    ) -> Result<()> {
        let tools = self.clone();
        let tool = tool.to_owned();
        let database = database.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut command = tools.command(&tool, &database);
            command
                .args(args)
                .stdout(Stdio::from(private_file(&output)?))
                .stderr(Stdio::from(private_file(&errors)?));
            if let Some(path) = input {
                command.stdin(Stdio::from(File::open(path)?));
            } else {
                command.stdin(Stdio::null());
            }
            let mut child = command.spawn().context("cannot start PostgreSQL tool")?;
            let started = Instant::now();
            loop {
                if let Some(status) = child.try_wait()? {
                    ensure!(
                        status.success(),
                        "PostgreSQL tool failed; inspect its private diagnostic file"
                    );
                    break;
                }
                if started.elapsed() > Duration::from_secs(600) {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("PostgreSQL tool timed out; partial artifacts retained");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        })
        .await??;
        Ok(())
    }
}

fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .context("artifact already exists or cannot be created")
}

fn new_directory(path: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .context("choose a new backup directory under an existing parent")?;
    Ok(())
}

pub fn file_hash(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut bytes = [0_u8; 65536];
    loop {
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        digest.update(&bytes[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[derive(Serialize, Deserialize)]
pub struct BackupManifest {
    pub manifest_version: u32,
    pub database: String,
    pub postgres_major: i32,
    pub snapshot_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
    pub duration_secs: f64,
    pub dump_sha256: String,
    pub dump_bytes: u64,
    pub tables: BTreeMap<String, TableFingerprint>,
    pub source_integrity: serde_json::Value,
}

pub async fn create(
    repository: &PgRepository,
    tools: &PgTools,
    directory: &Path,
) -> Result<BackupManifest> {
    let started = Instant::now();
    let major = tools.verify(&repository.pool).await?;
    let (database, schema): (String, String) =
        sqlx::query_as("SELECT current_database(),current_schema()::text")
            .fetch_one(&repository.pool)
            .await?;
    ensure!(
        database == tools.database && schema == "public",
        "backup requires the matching dedicated OIE database and public schema"
    );
    let check = repository.integrity().await?;
    ensure!(
        check["integrity_ok"] == true,
        "source integrity check failed; prepare a reviewed repair plan"
    );
    new_directory(directory)?;
    let mut tx = repository.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let snapshot: String = sqlx::query_scalar("SELECT pg_export_snapshot()")
        .fetch_one(&mut *tx)
        .await?;
    let snapshot_at = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await?;
    let tables = resilience::fingerprints(&mut tx).await?;
    tools
        .run(
            "pg_dump",
            &tools.database,
            vec![
                "--format=custom".into(),
                "--no-owner".into(),
                "--no-acl".into(),
                format!("--snapshot={snapshot}"),
            ],
            None,
            directory.join("database.dump"),
            directory.join("dump-private-stderr.txt"),
        )
        .await?;
    tx.commit().await?;
    tools
        .run(
            "pg_restore",
            &tools.database,
            vec!["--list".into()],
            Some(directory.join("database.dump")),
            directory.join("archive-toc.txt"),
            directory.join("list-private-stderr.txt"),
        )
        .await?;
    let manifest = BackupManifest {
        manifest_version: 1,
        database: tools.database.clone(),
        postgres_major: major,
        snapshot_at,
        completed_at: Utc::now(),
        duration_secs: started.elapsed().as_secs_f64(),
        dump_sha256: file_hash(&directory.join("database.dump"))?,
        dump_bytes: std::fs::metadata(directory.join("database.dump"))?.len(),
        tables,
        source_integrity: check,
    };
    serde_json::to_writer_pretty(private_file(&directory.join("manifest.json"))?, &manifest)?;
    tracing::info!(action="backup_created",database=%manifest.database,bytes=manifest.dump_bytes,"consistent logical backup verified; raw artifact path is private");
    Ok(manifest)
}

pub async fn restore(
    source: &PgRepository,
    source_url: &str,
    tools: &PgTools,
    directory: &Path,
    target: &str,
) -> Result<serde_json::Value> {
    let started = Instant::now();
    ensure!(
        target.starts_with("oie_restore_")
            && target.len() <= 63
            && target
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
        "restore requires a fresh oie_restore_* database name"
    );
    let manifest: BackupManifest =
        serde_json::from_reader(File::open(directory.join("manifest.json"))?)?;
    let mut target_url = url::Url::parse(source_url)?;
    ensure!(
        !target_url.query_pairs().any(|(key, _)| key == "options"),
        "restoration uses a whole database, not a scoped search_path URL"
    );
    target_url.set_path(target);
    ensure!(
        manifest.manifest_version == 1,
        "unsupported backup manifest version"
    );
    ensure!(
        target != manifest.database && target != tools.database,
        "restoration cannot target the source database"
    );
    ensure!(
        tools.verify(&source.pool).await? == manifest.postgres_major,
        "restore PostgreSQL major version mismatch"
    );
    ensure!(
        file_hash(&directory.join("database.dump"))? == manifest.dump_sha256,
        "backup archive checksum mismatch"
    );
    ensure!(
        std::fs::metadata(directory.join("database.dump"))?.len() == manifest.dump_bytes,
        "backup archive size mismatch"
    );
    let run_id = uuid::Uuid::new_v4();
    // No --clean, --create, DROP or overwrite path: duplicate database names fail before restore.
    sqlx::QueryBuilder::<sqlx::Postgres>::new("CREATE DATABASE ")
        .push(target)
        .push(" TEMPLATE template0")
        .build()
        .execute(&source.pool)
        .await?;
    tools
        .run(
            "pg_restore",
            target,
            vec![
                "--no-owner".into(),
                "--no-acl".into(),
                "--exit-on-error".into(),
                format!("--dbname={target}"),
            ],
            Some(directory.join("database.dump")),
            directory.join(format!("restore-{run_id}-stdout.txt")),
            directory.join(format!("restore-{run_id}-private-stderr.txt")),
        )
        .await?;
    let repository = PgRepository::connect(target_url.as_str()).await?;
    let mut tx = repository.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let restored = resilience::fingerprints(&mut tx).await?;
    ensure!(
        restored == manifest.tables,
        "restored record counts or integrity fingerprints differ"
    );
    tx.commit().await?;
    repository.migrate().await?;
    let integrity = repository.integrity().await?;
    ensure!(
        integrity["ok"] == true,
        "restored application integrity or migration check failed"
    );
    let mut tx = repository.pool.begin().await?;
    let upgraded = resilience::fingerprints(&mut tx).await?;
    tx.commit().await?;
    for table in EVIDENCE_TABLES {
        ensure!(
            upgraded.get(*table) == manifest.tables.get(*table),
            "migration altered historical evidence table fingerprints"
        );
    }
    let documents = repository
        .search(&crate::model::SearchQuery {
            limit: Some(1),
            ..Default::default()
        })
        .await?;
    if manifest.tables["documents"].records > 0 {
        ensure!(
            !documents.is_empty() && documents[0].evidence_count > 0,
            "restored application read/provenance check failed"
        );
    }
    let result = json!({"restore_id":run_id,"target_database":target,"snapshot_at":manifest.snapshot_at,"verified_at":Utc::now(),"rto_seconds":started.elapsed().as_secs_f64(),"rto_definition":"create isolated DB through archive restore, exact fingerprints, migrations, integrity and application read","recovery_point":"exported consistent snapshot; later committed changes are not included","production_rpo_guarantee":null,"tables":manifest.tables,"exact_restore_match":true,"historical_evidence_after_migration_unchanged":true,"application_read_ok":true,"integrity":integrity});
    resilience::audit(
        &repository.pool,
        "local_database_operator",
        "isolated_restore_verified",
        json!({"restore_id":run_id,"source_snapshot":manifest.snapshot_at}),
    )
    .await?;
    serde_json::to_writer_pretty(
        private_file(&directory.join(format!("restore-{run_id}-report.json")))?,
        &result,
    )?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_hash_detects_mutation_and_private_writes_do_not_overwrite() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("oie-backup-hash-{}", uuid::Uuid::new_v4()));
        private_file(&path)
            .unwrap()
            .write_all(b"synthetic backup")
            .unwrap();
        let first = file_hash(&path).unwrap();
        assert!(private_file(&path).is_err());
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"corrupt")
            .unwrap();
        assert_ne!(first, file_hash(&path).unwrap());
    }
}
