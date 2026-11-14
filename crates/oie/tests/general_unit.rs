use anyhow::Result;
use oie::{
    semantic::{Config, SemanticExtractor, extract::RuleExtractor},
    semantic_general::{self, GeneralExtractor, Mode},
};
fn cfg() -> Config {
    serde_json::from_str(include_str!("../../../config/semantics.example.json")).unwrap()
}
#[test]
fn novel_multilingual_names_are_grounded_without_invented_identifiers() -> Result<()> {
    for text in [
        "Juniper Institute purchased Cedar Foundation in 2024.",
        "한빛 연구소는 새봄 재단을 인수했다.",
        "Instituto Aurora adquirió Fundación Cedro.",
    ] {
        let c = semantic_general::prepare_config("", text, &cfg(), Mode::Full)?;
        let r = GeneralExtractor { mode: Mode::Full }.extract("", text, "fixture", true, &c)?;
        assert_eq!(r.mentions.len(), 2, "{text}");
        assert_eq!(r.claims.len(), 1, "{text}");
        assert!(
            r.candidates
                .iter()
                .all(|c| c.identifier.is_none() && c.state == "requires_review")
        );
        for m in &r.mentions {
            assert_eq!(&text[m.span.start..m.span.end], m.span.text);
        }
    }
    Ok(())
}
#[test]
fn passive_negation_modality_and_historical_context_remain_separate() -> Result<()> {
    for (text, polarity, modality, subject) in [
        (
            "Beryl was acquired by Atlas in 2024.",
            true,
            "asserted",
            "Atlas",
        ),
        (
            "Atlas has not acquired Beryl in 2024.",
            false,
            "asserted",
            "Atlas",
        ),
        (
            "Atlas might acquire Beryl in 2030.",
            true,
            "possibility",
            "Atlas",
        ),
    ] {
        let r = GeneralExtractor { mode: Mode::Full }.extract("", text, "fixture", true, &cfg())?;
        assert_eq!(r.claims.len(), 1);
        assert_eq!(r.claims[0].polarity, polarity);
        assert_eq!(r.claims[0].modality, modality);
        assert_eq!(
            r.mentions
                .iter()
                .find(|m| m.local_id == r.claims[0].subject)
                .unwrap()
                .span
                .text,
            subject
        );
    }
    let text = "Old Harbor Institute is mentioned without a known date.";
    assert!(
        RuleExtractor
            .extract("", text, "fixture", true, &cfg())?
            .candidates
            .iter()
            .any(|c| c.state == "candidate")
    );
    assert!(
        GeneralExtractor { mode: Mode::Full }
            .extract("", text, "fixture", true, &cfg())?
            .candidates
            .iter()
            .all(|c| c.state != "candidate")
    );
    assert!(
        GeneralExtractor { mode: Mode::Full }
            .extract("", "Mira Vale purchased Beryl.", "fixture", true, &cfg())?
            .claims
            .is_empty()
    );
    Ok(())
}

#[test]
fn expanded_attribution_cannot_become_an_unattributed_assertion() -> Result<()> {
    let text = "Según Gazette, Instituto Aurora adquirió Fundación Cedro.";
    let c = semantic_general::prepare_config("", text, &cfg(), Mode::Full)?;
    let r = GeneralExtractor { mode: Mode::Full }.extract("", text, "fixture", true, &c)?;
    assert_eq!(r.claims.len(), 1);
    assert!(r.claims[0].attribution.is_some());
    assert_eq!(r.claims[0].verification, "unverified");
    Ok(())
}
