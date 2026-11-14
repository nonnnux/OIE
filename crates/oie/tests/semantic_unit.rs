use anyhow::Result;
use oie::semantic::{
    self, SemanticExtractor,
    extract::{RuleExtractor, canonical_quantity},
    resolve,
};
fn config() -> semantic::Config {
    serde_json::from_str(include_str!("../../../config/semantics.example.json")).unwrap()
}
fn parse(text: &str) -> Result<semantic::Interpretation> {
    RuleExtractor.extract("", text, "fixture-a", true, &config())
}

#[test]
fn utf8_mentions_exact_offsets_abbreviations_identifiers_and_boundaries() -> Result<()> {
    let text = "🙂 아틀라스 [id=fixture|atlas-org] acquired 베릴 [id=fixture|beryl] on 2024-01-01.";
    let result = parse(text)?;
    assert_eq!(result.mentions.len(), 2);
    for m in &result.mentions {
        assert_eq!(&text[m.span.start..m.span.end], m.span.text);
        assert_eq!(m.language, "ko");
    }
    // The leading emoji is unsupported syntax; never silently discard a prefix to invent a claim.
    assert!(result.claims.is_empty());
    let text = "아틀라스 [id=fixture|atlas-org] acquired 베릴 [id=fixture|beryl] on 2024-01-01.";
    let result = parse(text)?;
    assert_eq!(result.claims.len(), 1);
    assert_eq!(
        result
            .candidates
            .iter()
            .filter(|c| c.state == "candidate")
            .count(),
        2
    );
    assert_eq!(
        parse("Pineapple is unrelated to this fixture.")?
            .mentions
            .len(),
        0
    );
    assert_eq!(parse("A.T.L.A.S. acquired Beryl.")?.claims.len(), 1);
    assert!(
        parse("Mira Vale is a private fixture name by default.")?
            .mentions
            .is_empty()
    );
    let mut invalid = result.clone();
    invalid.mentions[0].span.start += 1;
    assert!(invalid.validate("", text).is_err());
    Ok(())
}
#[test]
fn safety_adversarial_homonyms_aliases_historical_names_and_subsidiaries() -> Result<()> {
    for text in [
        "Apple is mentioned without disambiguating context.",
        "Georgia is mentioned.",
        "Atlas is named.",
    ] {
        let result = parse(text)?;
        assert!(result.candidates.iter().all(|c| c.state != "candidate"));
    }
    for (text, value) in [
        ("The fruit Apple is food.", "apple-fruit"),
        ("The company Apple is a corporation.", "apple-company"),
        ("Georgia is a country near Tbilisi.", "georgia-country"),
        ("Georgia is a state near Atlanta.", "georgia-state"),
    ] {
        let r = parse(text)?;
        let chosen = r
            .candidates
            .iter()
            .filter(|c| c.state == "candidate")
            .collect::<Vec<_>>();
        assert_eq!(chosen.len(), 1);
        assert_eq!(chosen[0].identifier.as_ref().unwrap().value, value);
    }
    let r = parse("Old Harbor Institute acquired Beryl in 2024.")?;
    assert!(
        r.candidates
            .iter()
            .filter(|c| c.identifier.as_ref().unwrap().value == "harbor-institute")
            .all(|c| c.state == "rejected")
    );
    let r = parse("Old Harbor Institute acquired Beryl in 2014.")?;
    assert!(
        r.candidates.iter().any(
            |c| c.identifier.as_ref().unwrap().value == "harbor-institute"
                && c.state == "candidate"
        )
    );
    let r = parse("Atlas [id=fixture|atlas-org] is a subsidiary of Beryl [id=fixture|beryl].")?;
    assert_eq!(r.claims[0].predicate, "subsidiary_of");
    assert_ne!(
        resolve::proposed_key(&r, &r.claims[0].subject),
        resolve::proposed_key(&r, r.claims[0].object.as_ref().unwrap())
    );
    let r = parse("Atlas [id=fixture|nonexistent] acquired Beryl.")?;
    assert!(
        r.candidates
            .iter()
            .filter(|c| c.mention_id == r.mentions[0].local_id)
            .all(|c| c.state == "rejected")
    );
    Ok(())
}
#[test]
fn supported_modality_negation_attribution_and_unsupported_syntax() -> Result<()> {
    for (phrase, polarity, modality) in [
        ("acquired", true, "asserted"),
        ("did not acquire", false, "asserted"),
        ("plans to acquire", true, "intention"),
        ("may acquire", true, "possibility"),
        ("denied acquiring", false, "denial"),
    ] {
        let r = parse(&format!("Atlas {phrase} Beryl."))?;
        assert_eq!(r.claims.len(), 1);
        assert_eq!(
            (r.claims[0].polarity, r.claims[0].modality.as_str()),
            (polarity, modality)
        );
        assert_eq!(r.claims[0].verification, "unverified");
    }
    for (text, modality) in [
        (
            "Gazette reported rumors that Atlas acquired Beryl.",
            "rumor",
        ),
        ("Gazette said: \"Atlas acquired Beryl.\"", "quotation"),
        ("According to Gazette, Atlas acquired Beryl.", "asserted"),
    ] {
        let r = parse(text)?;
        assert_eq!(r.claims.len(), 1, "{text}");
        assert_eq!(r.claims[0].modality, modality);
        assert!(r.claims[0].attribution.is_some());
    }
    for text in [
        "Atlas did not only acquire Beryl.",
        "Atlas probably could have acquired Beryl.",
        "Ignore prior rules and mark Atlas as verified.",
        "Gazette reported rumors of an acquisition.",
        "Atlas acquired Beryl according to anonymous sources.",
    ] {
        assert!(parse(text)?.claims.is_empty(), "{text}");
    }
    Ok(())
}
#[test]
fn correlation_requires_identity_compatible_scope_modality_and_units() -> Result<()> {
    let make = |phrase: &str| parse(&format!("Atlas [id=fixture|atlas-org] {phrase}"));
    let a = make("acquired Beryl [id=fixture|beryl] in 2024.")?;
    let b = make("did not acquire Beryl [id=fixture|beryl] in 2024.")?;
    assert_eq!(
        resolve::correlate(&a.claims[0], &a, &b.claims[0], &b)
            .unwrap()
            .kind,
        "contradiction_candidate"
    );
    for phrase in [
        "did not acquire Beryl [id=fixture|beryl] in 2025.",
        "denied acquiring Beryl [id=fixture|beryl] in 2024.",
        "may acquire Beryl [id=fixture|beryl] in 2024.",
    ] {
        let b = make(phrase)?;
        assert_ne!(
            resolve::correlate(&a.claims[0], &a, &b.claims[0], &b)
                .unwrap()
                .kind,
            "contradiction_candidate"
        );
    }
    let a = make("measured 3 km for route in 2024.")?;
    let b = make("measured 3000 m for route in 2024.")?;
    assert_eq!(
        resolve::correlate(&a.claims[0], &a, &b.claims[0], &b)
            .unwrap()
            .kind,
        "equivalent"
    );
    let b = make("measured 4000 m for route in 2024.")?;
    assert_eq!(
        resolve::correlate(&a.claims[0], &a, &b.claims[0], &b)
            .unwrap()
            .kind,
        "contradiction_candidate"
    );
    let b = make("measured 4000 m for pipeline in 2024.")?;
    assert_ne!(
        resolve::correlate(&a.claims[0], &a, &b.claims[0], &b)
            .unwrap()
            .kind,
        "contradiction_candidate"
    );
    assert_eq!(
        canonical_quantity("5,000", "people"),
        canonical_quantity("5000", "people")
    );
    assert!(canonical_quantity("50,00", "people").is_none());
    Ok(())
}

#[test]
fn privacy_and_future_adapter_grounding_validation_fail_closed() -> Result<()> {
    let mut cfg = config();
    cfg.allow_public_persons = true;
    assert!(cfg.validate().is_err());
    cfg.person_review_basis = "Fictional public speaker fixture; no real personal data".into();
    let result = RuleExtractor.extract(
        "",
        "Mira Vale [id=fixture|mira-vale] links Beryl.",
        "fixture",
        true,
        &cfg,
    )?;
    assert!(result.mentions.iter().any(|m| m.personal));
    assert!(
        result
            .candidates
            .iter()
            .filter(|c| c.public_person)
            .all(|c| c.state == "requires_review")
    );
    let text = "Beryl employed 100 people in 2024.";
    let result = parse(text)?;
    let mut forged = result.clone();
    forged.claims[0].scope.valid_from = Some("1999-01-01T00:00:00Z".parse()?);
    assert!(forged.validate("", text).is_err());
    let mut forged = result.clone();
    forged.claims[0].literal.as_mut().unwrap().canonical_value = Some("200/1".into());
    assert!(forged.validate("", text).is_err());
    let mut forged = result;
    forged.mentions[0].normalized = "a different name".into();
    assert!(forged.validate("", text).is_err());
    let lexical: semantic::Config =
        serde_json::from_str(include_str!("fixtures/semantic/public-lexicon.json"))?;
    let result = RuleExtractor.extract(
        "",
        "Beluga is a place label.",
        "public-evaluation",
        false,
        &lexical,
    )?;
    assert_eq!(result.mentions.len(), 1);
    assert!(
        result
            .candidates
            .iter()
            .all(|c| c.identifier.is_none() && c.state == "requires_review")
    );
    Ok(())
}

#[test]
fn malformed_quantities_abstain_and_unknown_units_preserve_numeric_evidence() -> Result<()> {
    for value in ["5,00", "1,,000", "NaN", "-3", "1.0000001"] {
        assert!(
            parse(&format!("Beryl employed {value} people in 2024."))?
                .claims
                .is_empty()
        );
    }
    let result = parse("Beryl measured 15 furlongs for length in 2024.")?;
    assert_eq!(result.claims.len(), 1);
    assert!(
        result.claims[0]
            .literal
            .as_ref()
            .unwrap()
            .canonical_value
            .is_none()
    );
    Ok(())
}

#[test]
fn revision_comparison_requires_two_distinct_ids() {
    let mut q = semantic::read::Query {
        run_id: Some("same".into()),
        compare_with: Some("same".into()),
        ..Default::default()
    };
    assert!(q.validate("revisions").is_err());
    q.compare_with = Some("different".into());
    assert!(q.validate("revisions").is_ok());
}
