use std::{sync::Arc, time::Duration};

use anyhow::Result;
use tokio::sync::watch;

use crate::{
    collector::HttpCollector, config::Registry, coordination::backoff_ms,
    pipeline::execute_claimed, storage::Repository,
};

pub async fn tick(
    repository: &dyn Repository,
    http: &HttpCollector,
    shutdown: watch::Receiver<bool>,
) -> Result<bool> {
    let recovered = repository.recover_expired().await?;
    if recovered > 0 {
        tracing::warn!(recovered, "expired collection leases recovered");
    }
    let Some(run) = repository.claim_due().await? else {
        return Ok(false);
    };
    // Source failures are audited by the pipeline; another due source must still be attempted.
    let _ = execute_claimed(repository, http, &run.source, run.id, shutdown).await;
    Ok(true)
}

pub async fn worker(
    repository: Arc<dyn Repository>,
    registry: Registry,
    poll: Duration,
    mut shutdown: watch::Receiver<bool>,
) -> Result<()> {
    registry.validate()?;
    for source in &registry.sources {
        repository.register_source(source).await?;
        repository
            .configure_schedule(&source.id, source.enabled && source.schedule.is_some())
            .await?;
    }
    let http = HttpCollector::new(&registry.user_agent, registry.http)?;
    let mut failures = 0_u32;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let result = tick(repository.as_ref(), &http, shutdown.clone()).await;
        let delay = match result {
            Ok(worked) => {
                failures = 0;
                if worked { Duration::ZERO } else { poll }
            }
            Err(_) => {
                failures = failures.saturating_add(1);
                tracing::error!(
                    error_code = "worker_database_unavailable",
                    failures,
                    "worker will retry database coordination"
                );
                Duration::from_millis(
                    backoff_ms(
                        poll.as_millis().max(100) as u64,
                        failures,
                        uuid::Uuid::new_v4().as_u128(),
                    )
                    .min(30_000),
                )
            }
        };
        tokio::select! {_=shutdown.changed()=>break,_=tokio::time::sleep(delay)=>{}}
    }
    Ok(())
}
