//! Offline evaluation transport. Inputs and outputs are authored benchmark fixtures only.
use anyhow::{Result, ensure};
use oie::semantic::{Config, SemanticExtractor, extract::RuleExtractor, resolve};
use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn main() -> Result<()> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "config/semantics.example.json".into());
    let config: Config = serde_json::from_slice(&std::fs::read(path)?)?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        ensure!(line.len() <= 2 * 1024 * 1024, "evaluation input too large");
        let case: Value = serde_json::from_str(&line)?;
        let text = case["text"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("text required"))?;
        let synthetic = case["synthetic"].as_bool().unwrap_or(true);
        let conservative = RuleExtractor.extract("", text, "evaluation", synthetic, &config)?;
        let alias = RuleExtractor::alias_only("", text, "evaluation", synthetic, &config)?;
        let mut output = json!({"id":case["id"],"method":oie::semantic::EXTRACTOR_ID,"version":oie::semantic::EXTRACTOR_VERSION,"conservative":conservative,"alias_first":alias});
        if let Some(text) = case["comparison"].as_str() {
            for (strategy, left, right) in [
                (
                    "conservative",
                    &conservative,
                    RuleExtractor.extract("", text, "evaluation", synthetic, &config)?,
                ),
                (
                    "alias_first",
                    &alias,
                    RuleExtractor::alias_only("", text, "evaluation", synthetic, &config)?,
                ),
            ] {
                let relation = left
                    .claims
                    .first()
                    .zip(right.claims.first())
                    .and_then(|(a, b)| resolve::correlate(a, left, b, &right))
                    .map(|v| v.kind);
                output[format!("{strategy}_relation")] = json!(relation);
            }
        }
        writeln!(out, "{output}")?;
    }
    Ok(())
}
