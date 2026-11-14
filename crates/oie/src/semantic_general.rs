//! Additive CPU research extractor. Phase 2.5 rules and automatic-promotion policy stay intact.
use crate::semantic::{
    Alias, CatalogEntity, Claim, Config, Interpretation, Mention, SemanticExtractor, Span,
    extract::{self, ClaimExtractor, RuleClaimExtractor},
    resolve,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const METHOD: &str = "oie.semantic_general";
pub const VERSION: &str = "0.1.0";
pub fn kernel_fingerprint() -> String {
    crate::normalize::sha256(
        concat!(
            include_str!("semantic_general.rs"),
            include_str!("semantic/mod.rs"),
            include_str!("semantic/extract.rs"),
            include_str!("semantic/resolve.rs")
        )
        .as_bytes(),
    )
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Full,
    NoNewNames,
    NoContextGuard,
    NoExpandedClaims,
    NoParticles,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::NoNewNames => "no_new_names",
            Self::NoContextGuard => "no_context_guard",
            Self::NoExpandedClaims => "no_expanded_claims",
            Self::NoParticles => "no_particles",
        }
    }
}
pub struct GeneralExtractor {
    pub mode: Mode,
}

fn words(text: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() || c == '-' {
            start.get_or_insert(i);
        } else if let Some(a) = start.take() {
            out.push((a, i, &text[a..i]));
        }
    }
    if let Some(a) = start {
        out.push((a, text.len(), &text[a..]));
    }
    out
}
fn capital(s: &str) -> bool {
    s.chars().next().is_some_and(char::is_uppercase)
}
fn strip_particle(s: &str) -> &str {
    for p in [
        "에서는",
        "에서",
        "으로",
        "은",
        "는",
        "이",
        "가",
        "을",
        "를",
        "와",
        "과",
        "에",
    ] {
        if let Some(name) = s.strip_suffix(p)
            && !name.is_empty()
        {
            return name;
        }
    }
    s
}
fn novel_names(text: &str) -> Vec<(String, String, String)> {
    let tokens = words(text);
    let lower = text.to_lowercase();
    let institution_context = ["agency", "research", "standards", "institute", "announced"]
        .iter()
        .any(|cue| lower.contains(cue));
    let mut result = BTreeSet::<(String, String, String)>::new();
    for (i, (_, end, word)) in tokens.iter().enumerate() {
        let category = match *word {
            "Institute" | "Foundation" | "University" | "Agency" => Some("organization"),
            "Council" | "Ministry" | "Board" | "Commission" | "Department" | "Bureau" => {
                Some("government_institution")
            }
            "Lake" | "Islands" | "Valley" => Some("location"),
            "Project" => Some("named_project"),
            "Summit" | "Expo" | "Forum" => Some("public_event"),
            _ => None,
        };
        if let Some(category) = category {
            let mut begin = i;
            while begin > 0
                && i - begin < 3
                && capital(tokens[begin - 1].2)
                && !["The", "According", "In", "On"].contains(&tokens[begin - 1].2)
                && text[tokens[begin - 1].1..tokens[begin].0]
                    .chars()
                    .all(char::is_whitespace)
            {
                begin -= 1;
            }
            if begin < i {
                result.insert((
                    text[tokens[begin].0..*end].into(),
                    category.into(),
                    "en".into(),
                ));
            }
        }
        if ["Lake", "Mount"].contains(word) && i + 1 < tokens.len() && capital(tokens[i + 1].2) {
            result.insert((
                text[tokens[i].0..tokens[i + 1].1].into(),
                "location".into(),
                "en".into(),
            ));
        }
        if (3..=8).contains(&word.len())
            && word.chars().all(|c| c.is_ascii_uppercase())
            && institution_context
        {
            result.insert((word.to_string(), "organization".into(), "und".into()));
        }
        if [
            "Instituto",
            "Fundación",
            "Ministerio",
            "Proyecto",
            "Museo",
            "Institut",
            "Fondation",
        ]
        .contains(word)
            && i + 1 < tokens.len()
            && capital(tokens[i + 1].2)
        {
            let mut last = i + 1;
            while last + 1 < tokens.len()
                && last - i < 3
                && capital(tokens[last + 1].2)
                && text[tokens[last].1..tokens[last + 1].0]
                    .chars()
                    .all(char::is_whitespace)
            {
                last += 1;
            }
            let category = if *word == "Proyecto" {
                "named_project"
            } else if *word == "Ministerio" {
                "government_institution"
            } else {
                "organization"
            };
            result.insert((
                text[tokens[i].0..tokens[last].1].into(),
                category.into(),
                if ["Institut", "Fondation"].contains(word) {
                    "fr"
                } else {
                    "es"
                }
                .into(),
            ));
        }
        let clean = strip_particle(word);
        for (suffix, category) in [
            ("연구소", "organization"),
            ("재단", "organization"),
            ("위원회", "government_institution"),
            ("시청", "government_institution"),
            ("프로젝트", "named_project"),
        ] {
            if clean.ends_with(suffix)
                && clean
                    .chars()
                    .any(|c| ('\u{ac00}'..='\u{d7af}').contains(&c))
            {
                let begin = if clean == suffix
                    && i > 0
                    && tokens[i - 1]
                        .2
                        .chars()
                        .all(|c| ('\u{ac00}'..='\u{d7af}').contains(&c))
                {
                    tokens[i - 1].0
                } else {
                    tokens[i].0
                };
                let end = tokens[i].0 + clean.len();
                if text[begin..end].len() > suffix.len() {
                    result.insert((text[begin..end].into(), category.into(), "ko".into()));
                }
            }
        }
    }
    result
        .into_iter()
        .filter(|(s, _, _)| s.len() <= 128)
        .take(64)
        .collect()
}

pub fn prepare_config(title: &str, body: &str, base: &Config, mode: Mode) -> Result<Config> {
    ensure!(
        title.len() + body.len() <= 1024 * 1024,
        "research input exceeds 1 MiB"
    );
    let mut cfg = base.clone();
    if !matches!(mode, Mode::NoNewNames) {
        for (name, category, language) in novel_names(&format!("{title}\n{body}")) {
            if cfg
                .entities
                .iter()
                .flat_map(|e| &e.aliases)
                .any(|a| extract::normalized(&a.text) == extract::normalized(&name))
            {
                continue;
            }
            cfg.entities.push(CatalogEntity {
                identifier: None,
                category,
                aliases: vec![Alias {
                    text: name,
                    language: Some(language),
                    valid_from: None,
                    valid_to: None,
                }],
                context: vec![],
                sources: vec![],
                public_person: false,
            });
        }
    }
    let suffix = format!("|{METHOD}:{VERSION}:{}", mode.name());
    if !cfg.revision.ends_with(&suffix) {
        cfg.revision.push_str(&suffix);
    }
    cfg.validate()?;
    Ok(cfg)
}

fn mentions(title: &str, body: &str, cfg: &Config, mode: Mode) -> Result<Vec<Mention>> {
    let mut found = extract::recognize(title, body, cfg)?;
    if matches!(mode, Mode::NoParticles) {
        return Ok(found);
    }
    for (field, text) in [("title", title), ("body", body)] {
        for e in &cfg.entities {
            if e.public_person || e.category.to_lowercase().contains("person") {
                continue;
            }
            for alias in &e.aliases {
                if !alias
                    .text
                    .chars()
                    .any(|c| ('\u{ac00}'..='\u{d7af}').contains(&c))
                {
                    continue;
                }
                for (at, _) in text.match_indices(&alias.text) {
                    let end = at + alias.text.len();
                    let tail = text[end..].split_whitespace().next().unwrap_or("");
                    if ![
                        "은", "는", "이", "가", "을", "를", "와", "과", "에", "에서", "으로",
                    ]
                    .contains(&tail)
                        || !extract::boundary(text, at, end + tail.len())
                        || found
                            .iter()
                            .any(|m| m.span.field == field && m.span.start < end && at < m.span.end)
                    {
                        continue;
                    }
                    let start = text[..at]
                        .char_indices()
                        .rev()
                        .nth(79)
                        .map_or(0, |(i, _)| i);
                    let stop = text[end..]
                        .char_indices()
                        .nth(80)
                        .map_or(text.len(), |(i, _)| end + i);
                    let span = Span::new(field, text, at, end)?;
                    found.push(Mention {
                        local_id: crate::knowledge::stable_id(
                            "span",
                            &(field, at, end, &span.text),
                        )?,
                        normalized: extract::normalized(&span.text),
                        span,
                        context: Span::new(field, text, start, stop)?,
                        language: "ko".into(),
                        categories: vec![e.category.clone()],
                        personal: false,
                        reported_identifier: None,
                    });
                }
            }
        }
    }
    found.sort_by(|a, b| (&a.span.field, a.span.start).cmp(&(&b.span.field, b.span.start)));
    ensure!(found.len() <= 128, "too many research mentions");
    Ok(found)
}

fn expanded(title: &str, body: &str, ms: &[Mention], base: &[Claim]) -> Result<Vec<Claim>> {
    let mut out = Vec::new();
    for (field, text) in [("title", title), ("body", body)] {
        for (start, sentence) in extract::sentences(field, text, ms) {
            if base
                .iter()
                .any(|c| c.span.field == field && c.span.start == start)
            {
                continue;
            }
            let mut end = start + sentence.len();
            while end > start && matches!(text[..end].chars().next_back(), Some('.' | '!' | '?')) {
                end -= 1;
            }
            let within = ms
                .iter()
                .filter(|m| m.span.field == field && m.span.start >= start && m.span.end <= end)
                .collect::<Vec<_>>();
            if !(2..=3).contains(&within.len()) {
                continue;
            }
            let speaker = if within.len() == 3
                && ["According to ", "Según "].contains(&&text[start..within[0].span.start])
                && &text[within[0].span.end..within[1].span.start] == ", "
            {
                Some(within[0])
            } else {
                None
            };
            if within.len() == 3 && speaker.is_none() {
                continue;
            }
            let (a, b) = if speaker.is_some() {
                (within[1], within[2])
            } else {
                (within[0], within[1])
            };
            if speaker.is_none() && a.span.start != start {
                continue;
            }
            let between = &text[a.span.end..b.span.start];
            let after = &text[b.span.end..end];
            let mut subject = a;
            let mut object = b;
            let mut tail = after;
            let phrase = match between {
                " purchased " | " bought " | " has acquired " => " acquired ",
                " has not acquired " => " did not acquire ",
                " might acquire " | " could acquire " => " may acquire ",
                " wants to acquire " | " intends to purchase " => " intends to acquire ",
                " was acquired by " => {
                    subject = b;
                    object = a;
                    " acquired "
                }
                " adquirió " | " ha adquirido " => " acquired ",
                " no adquirió " => " did not acquire ",
                " planea adquirir " => " plans to acquire ",
                " puede adquirir " => " may acquire ",
                " negó adquirir " => " denied acquiring ",
                " a acquis " => " acquired ",
                " n’a pas acquis " => " did not acquire ",
                "가 " | "는 " | "은 " | "이 " => {
                    let choices = [
                        ("을 인수했다", " acquired "),
                        ("를 인수했다", " acquired "),
                        ("을 인수하지 않았다", " did not acquire "),
                        ("를 인수하지 않았다", " did not acquire "),
                        ("을 인수할 계획이다", " plans to acquire "),
                        ("를 인수할 계획이다", " plans to acquire "),
                        ("을 인수할 수 있다", " may acquire "),
                        ("를 인수할 수 있다", " may acquire "),
                        ("을 인수했다고 부인했다", " denied acquiring "),
                        ("를 인수했다고 부인했다", " denied acquiring "),
                    ];
                    let Some((suffix, canonical)) =
                        choices.iter().find(|(suffix, _)| after.starts_with(suffix))
                    else {
                        continue;
                    };
                    tail = &after[suffix.len()..];
                    *canonical
                }
                _ => continue,
            };
            // Only the recognized relation grammar is translated, never source evidence or IDs.
            let prefix =
                speaker.map_or(String::new(), |s| format!("According to {}, ", s.span.text));
            let canonical = format!(
                "{}{}{}{}{}.",
                prefix, subject.span.text, phrase, object.span.text, tail
            );
            let split = prefix.len() + subject.span.text.len() + phrase.len();
            let mut virtuals = vec![];
            if let Some(s) = speaker {
                let mut m = s.clone();
                m.span = Span::new("body", &canonical, 13, 13 + m.span.text.len())?;
                virtuals.push(m);
            }
            for (m, at) in [(subject, prefix.len()), (object, split)] {
                let mut m = m.clone();
                m.span = Span::new("body", &canonical, at, at + m.span.text.len())?;
                virtuals.push(m);
            }
            let (claims, _) = RuleClaimExtractor.claims("", &canonical, &virtuals)?;
            for mut c in claims {
                c.span = Span::new(field, text, start, start + sentence.len())?;
                if let Some(time) = &c.scope.time_span {
                    let Some(at) = sentence.rfind(&time.text) else {
                        continue;
                    };
                    c.scope.time_span = Some(Span::new(
                        field,
                        text,
                        start + at,
                        start + at + time.text.len(),
                    )?);
                }
                c.local_id = crate::knowledge::stable_id(
                    "general-claim",
                    &(
                        VERSION,
                        &c.span,
                        &c.subject,
                        &c.object,
                        &c.predicate,
                        c.polarity,
                        &c.modality_stack,
                        &c.scope,
                    ),
                )?;
                out.push(c);
            }
        }
    }
    Ok(out)
}

impl SemanticExtractor for GeneralExtractor {
    fn identity(&self) -> (&'static str, &'static str) {
        (METHOD, VERSION)
    }
    fn extract(
        &self,
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        config: &Config,
    ) -> Result<Interpretation> {
        let cfg = prepare_config(title, body, config, self.mode)?;
        let mentions = mentions(title, body, &cfg, self.mode)?;
        let (mut claims, unsupported_sentences) =
            RuleClaimExtractor.claims(title, body, &mentions)?;
        let baseline_claims = claims.len();
        if !matches!(self.mode, Mode::NoExpandedClaims) {
            claims.extend(expanded(title, body, &mentions, &claims)?);
        }
        let mut output = Interpretation {
            mentions,
            claims,
            unsupported_sentences,
            candidates: vec![],
        };
        let mut ranking = output.clone();
        if !matches!(self.mode, Mode::NoContextGuard) {
            for m in &mut ranking.mentions {
                let start = m.span.start - m.context.start;
                let end = m.span.end - m.context.start;
                m.context.text.replace_range(start..end, " ");
            }
        }
        output.candidates = resolve::generate(&ranking, source, synthetic, &cfg, false)?;
        if !matches!(self.mode, Mode::NoContextGuard) {
            for c in &mut output.candidates {
                let m = output
                    .mentions
                    .iter()
                    .find(|m| m.local_id == c.mention_id)
                    .unwrap();
                let historical = cfg
                    .entities
                    .iter()
                    .filter(|e| {
                        e.identifier
                            .as_ref()
                            .zip(c.identifier.as_ref())
                            .is_some_and(|(a, b)| a.namespace == b.namespace && a.value == b.value)
                    })
                    .flat_map(|e| &e.aliases)
                    .any(|a| {
                        extract::normalized(&a.text) == m.normalized
                            && (a.valid_from.is_some() || a.valid_to.is_some())
                    });
                let dated = output.claims.iter().any(|v| {
                    (v.subject == m.local_id || v.object.as_ref() == Some(&m.local_id))
                        && v.scope.valid_from.is_some()
                });
                if historical && !dated && c.identity_span.is_none() && c.state == "candidate" {
                    c.state = "requires_review".into();
                    c.signals
                        .push("historical_alias_without_recognized_event_scope".into());
                }
            }
        }
        output.unsupported_sentences = unsupported_sentences
            .saturating_sub(output.claims.len().saturating_sub(baseline_claims));
        output.validate(title, body)?;
        Ok(output)
    }
}

pub async fn interpret(
    pool: &sqlx::PgPool,
    evidence: uuid::Uuid,
    base: &Config,
    mode: Mode,
) -> Result<String> {
    let (title,body):(String,String)=sqlx::query_as("SELECT d.title,d.body FROM documents d JOIN document_evidence e ON e.document_id=d.id WHERE e.id=$1").bind(evidence).fetch_one(pool).await?;
    let cfg = prepare_config(&title, &body, base, mode)?;
    crate::semantic::store::interpret(
        pool,
        evidence,
        &cfg,
        &GeneralExtractor { mode },
        None,
        "initial",
    )
    .await
}
