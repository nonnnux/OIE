//! Authored fixture evaluation only; no network or automatic decisions.
use anyhow::{Result, ensure};
use oie::{
    semantic::{Config, SemanticExtractor, extract::RuleExtractor},
    semantic_general::{self, GeneralExtractor, Mode},
};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
fn main() -> Result<()> {
    let config: Config =
        serde_json::from_str(include_str!("../../../config/semantics.example.json"))?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        ensure!(line.len() <= 2 * 1024 * 1024, "fixture limit");
        let c: Value = serde_json::from_str(&line)?;
        let text = c["text"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("text required"))?;
        let mut output = json!({"id":c["id"],"method":semantic_general::METHOD,"version":semantic_general::VERSION,"kernel_sha256":semantic_general::kernel_fingerprint()});
        for (name, mode) in [
            ("general", Mode::Full),
            ("no_new_names", Mode::NoNewNames),
            ("no_context_guard", Mode::NoContextGuard),
            ("no_expanded_claims", Mode::NoExpandedClaims),
            ("no_particles", Mode::NoParticles),
        ] {
            let cfg = semantic_general::prepare_config("", text, &config, mode)?;
            let prediction =
                GeneralExtractor { mode }.extract("", text, "research-fixture", true, &cfg)?;
            output[name] = json!(prediction);
            if let Some(right) = c["comparison"].as_str() {
                let rcfg = semantic_general::prepare_config("", right, &config, mode)?;
                let r = GeneralExtractor { mode }.extract(
                    "",
                    right,
                    "research-fixture",
                    true,
                    &rcfg,
                )?;
                output[format!("{name}_relation")] = json!(
                    prediction
                        .claims
                        .first()
                        .zip(r.claims.first())
                        .and_then(|(a, b)| oie::semantic::resolve::correlate(a, &prediction, b, &r))
                        .map(|v| v.kind)
                );
            }
        }
        let baseline = RuleExtractor.extract("", text, "research-fixture", true, &config)?;
        output["phase25"] = json!(baseline);
        if let Some(right) = c["comparison"].as_str() {
            let r = RuleExtractor.extract("", right, "research-fixture", true, &config)?;
            output["phase25_relation"] = json!(
                baseline
                    .claims
                    .first()
                    .zip(r.claims.first())
                    .and_then(|(a, b)| oie::semantic::resolve::correlate(a, &baseline, b, &r))
                    .map(|v| v.kind)
            );
        }
        writeln!(out, "{output}")?;
    }
    Ok(())
}
