use super::*;
use chrono::{NaiveDate, TimeZone};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::UnicodeNormalization;

pub fn normalized(text: &str) -> String {
    text.nfc().flat_map(char::to_lowercase).collect()
}
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
pub(crate) fn boundary(text: &str, start: usize, end: usize) -> bool {
    text[..start].chars().next_back().is_none_or(|c| !word(c))
        && text[end..].chars().next().is_none_or(|c| !word(c))
}
fn folded(text: &str) -> (String, Vec<usize>, Vec<usize>) {
    let mut value = String::new();
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    for (at, c) in text.char_indices() {
        for lower in c.to_lowercase() {
            value.push(lower);
            for _ in 0..lower.len_utf8() {
                starts.push(at);
                ends.push(at + c.len_utf8());
            }
        }
    }
    (value, starts, ends)
}
pub fn recognize(title: &str, body: &str, config: &Config) -> Result<Vec<Mention>> {
    config.validate()?;
    ensure!(
        title.len() + body.len() <= 1024 * 1024,
        "semantic input exceeds 1 MiB"
    );
    let mut result = Vec::new();
    for (field, text) in [("title", title), ("body", body)] {
        let (lower, starts, ends) = folded(text);
        let protected = text
            .match_indices("[id=")
            .filter_map(|(at, _)| {
                text[at..]
                    .find(']')
                    .filter(|end| *end <= 520)
                    .map(|end| (at, at + end + 1))
            })
            .collect::<Vec<_>>();
        let mut matches = BTreeMap::<(usize, usize), BTreeSet<String>>::new();
        for entity in &config.entities {
            if (entity.public_person || entity.category.to_lowercase().contains("person"))
                && !config.allow_public_persons
            {
                continue;
            }
            for alias in &entity.aliases {
                let needle = normalized(&alias.text);
                for (at, _) in lower.match_indices(&needle) {
                    let start = starts[at];
                    let end = ends[at + needle.len() - 1];
                    if normalized(&text[start..end]) == needle
                        && boundary(text, start, end)
                        && !protected.iter().any(|(a, b)| *a <= start && end <= *b)
                    {
                        matches
                            .entry((start, end))
                            .or_default()
                            .insert(entity.category.clone());
                    }
                }
            }
        }
        let mut matches = matches.into_iter().collect::<Vec<_>>();
        matches.sort_by_key(|((start, end), _)| (*start, std::cmp::Reverse(*end)));
        let mut last_end = 0;
        for ((start, end), categories) in matches {
            if start < last_end {
                continue;
            }
            last_end = end;
            let context_start = text[..start]
                .char_indices()
                .rev()
                .nth(79)
                .map_or(0, |(at, _)| at);
            let context_end = text[end..]
                .char_indices()
                .nth(80)
                .map_or(text.len(), |(at, _)| end + at);
            let span = Span::new(field, text, start, end)?;
            let norm = normalized(&span.text);
            let languages = config
                .entities
                .iter()
                .flat_map(|e| &e.aliases)
                .filter(|a| normalized(&a.text) == norm)
                .filter_map(|a| a.language.clone())
                .collect::<BTreeSet<_>>();
            let language = if span
                .text
                .chars()
                .any(|c| ('\u{ac00}'..='\u{d7af}').contains(&c))
            {
                "ko".into()
            } else if span
                .text
                .chars()
                .any(|c| ('\u{3040}'..='\u{30ff}').contains(&c))
            {
                "ja".into()
            } else if languages.len() == 1 {
                languages.into_iter().next().unwrap()
            } else {
                "und".into()
            };
            let reported_identifier = text[end..]
                .strip_prefix(" [id=")
                .and_then(|s| s.find(']'))
                .filter(|n| *n <= 512)
                .map(|n| Span::new(field, text, end + 1, end + 6 + n))
                .transpose()?;
            result.push(Mention {
                local_id: stable_id("span", &(field, start, end, &span.text))?,
                span,
                normalized: norm,
                context: Span::new(field, text, context_start, context_end)?,
                personal: categories
                    .iter()
                    .any(|s| s.to_lowercase().contains("person")),
                categories: categories.into_iter().collect(),
                language,
                reported_identifier,
            });
            ensure!(
                result.len() <= 128,
                "too many mention spans; split the input explicitly"
            );
        }
    }
    Ok(result)
}

pub(crate) fn sentences<'a>(
    field: &str,
    text: &'a str,
    mentions: &[Mention],
) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut begin = 0;
    let mut quoted = false;
    for (i, c) in text.char_indices() {
        let inside_name = mentions
            .iter()
            .any(|m| m.span.field == field && m.span.start <= i && i < m.span.end);
        if c == '"' && !inside_name {
            quoted = !quoted;
        }
        let end = i + c.len_utf8();
        let after = text[end..].chars().next();
        let closing_quote = c == '"' && !quoted && text[..i].ends_with('.');
        if !inside_name
            && ((!quoted && matches!(c, '.' | '!' | '?')) || closing_quote)
            && after.is_none_or(char::is_whitespace)
        {
            let raw = &text[begin..end];
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                out.push((begin + raw.len() - raw.trim_start().len(), trimmed));
            }
            begin = end;
        }
    }
    let raw = &text[begin..];
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        out.push((begin + raw.len() - raw.trim_start().len(), trimmed));
    }
    out
}
pub trait ClaimExtractor: Send + Sync {
    fn claims(&self, title: &str, body: &str, mentions: &[Mention]) -> Result<(Vec<Claim>, usize)>;
}
pub struct RuleClaimExtractor;

fn date(value: &str) -> Option<DateTime<Utc>> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .and_then(|v| v.and_hms_opt(0, 0, 0))
        .map(|v| Utc.from_utc_datetime(&v))
}
fn scope(field: &str, source: &str, offset: usize, tail: &str, prospective: bool) -> Option<Scope> {
    let mut result = Scope {
        event_time: None,
        valid_from: None,
        valid_to: None,
        time_span: None,
        prospective,
    };
    if tail.is_empty() {
        return Some(result);
    }
    if let Some(value) = tail.strip_prefix(" on ") {
        if value.len() != 10 {
            return None;
        }
        let time = date(value)?;
        result.event_time = Some(time);
        result.valid_from = Some(time);
        result.valid_to = time.checked_add_signed(chrono::Duration::days(1));
    } else {
        let value = tail.strip_prefix(" in ")?;
        if value.len() != 4 || !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let year = value.parse::<i32>().ok()?;
        if !(1..9999).contains(&year) {
            return None;
        }
        result.valid_from = date(&format!("{year:04}-01-01"));
        result.valid_to = date(&format!("{:04}-01-01", year + 1));
    }
    result.time_span = Span::new(field, source, offset, offset + tail.len()).ok();
    Some(result)
}
pub fn canonical_quantity(value: &str, unit: &str) -> Option<(String, String)> {
    if value.contains(',') {
        let whole = value.split('.').next()?;
        let groups = whole.split(',').collect::<Vec<_>>();
        if groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3) {
            return None;
        }
    }
    let raw = value.replace(',', "");
    let mut parts = raw.split('.');
    let whole = parts.next()?;
    let fraction = parts.next().unwrap_or("");
    if parts.next().is_some()
        || whole.is_empty()
        || whole.len() > 15
        || fraction.len() > 6
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let denominator = 10_i128.pow(fraction.len() as u32);
    let amount = whole
        .parse::<i128>()
        .ok()?
        .checked_mul(denominator)?
        .checked_add(if fraction.is_empty() {
            0
        } else {
            fraction.parse::<i128>().ok()?
        })?;
    let (factor, name) = match unit {
        "people" => (1, "people"),
        "m" => (1, "m"),
        "km" => (1000, "m"),
        "g" => (1, "g"),
        "kg" => (1000, "g"),
        _ => return None,
    };
    let scaled = amount.checked_mul(factor)?;
    let mut divisor = denominator;
    let mut number = scaled;
    while divisor > 1 && number % 10 == 0 {
        number /= 10;
        divisor /= 10;
    }
    Some((format!("{number}/{divisor}"), name.into()))
}

pub(crate) fn validate_scope(value: &Scope) -> bool {
    match &value.time_span {
        None => {
            value.event_time.is_none() && value.valid_from.is_none() && value.valid_to.is_none()
        }
        Some(span) => scope(&span.field, &span.text, 0, &span.text, value.prospective).is_some_and(
            |expected| {
                expected.event_time == value.event_time
                    && expected.valid_from == value.valid_from
                    && expected.valid_to == value.valid_to
            },
        ),
    }
}

impl ClaimExtractor for RuleClaimExtractor {
    fn claims(&self, title: &str, body: &str, mentions: &[Mention]) -> Result<(Vec<Claim>, usize)> {
        let mut claims = Vec::new();
        let mut unsupported = 0;
        for (field, text) in [("title", title), ("body", body)] {
            for (start, sentence) in sentences(field, text, mentions) {
                let Some(mut end) = start.checked_add(sentence.len()) else {
                    continue;
                };
                let mut content = sentence.trim_end_matches(['.', '!', '?']);
                let ms = mentions
                    .iter()
                    .filter(|m| m.span.field == field && m.span.start >= start && m.span.end <= end)
                    .collect::<Vec<_>>();
                end = start + content.len();
                let mut attribution = None;
                let mut modality = "asserted";
                let mut subject_index = 0;
                if content.starts_with("According to ")
                    && ms.len() >= 2
                    && ms[0].span.start == start + "According to ".len()
                    && text.get(ms[0].span.end..ms[1].span.start) == Some(", ")
                {
                    attribution = Some(ms[0].local_id.clone());
                    subject_index = 1;
                } else if ms.len() >= 2 && ms[0].span.start == start {
                    let between = &text[ms[0].span.end..ms[1].span.start];
                    if between == " reported rumors that " {
                        attribution = Some(ms[0].local_id.clone());
                        subject_index = 1;
                        modality = "rumor";
                    } else if between == " said: \"" && content.ends_with('"') {
                        attribution = Some(ms[0].local_id.clone());
                        subject_index = 1;
                        modality = "quotation";
                        content = content.strip_suffix('"').unwrap().trim_end_matches('.');
                        end = start + content.len();
                    }
                }
                let Some(subject) = ms.get(subject_index) else {
                    unsupported += 1;
                    continue;
                };
                if attribution.is_none() && subject.span.start != start {
                    unsupported += 1;
                    continue;
                }
                let mut after = subject.span.end;
                // An explicit identifier remains evidence; it is not part of the entity-name span.
                if text[after..end].starts_with(" [id=") {
                    if let Some(close) = text[after..end].find(']') {
                        after += close + 1;
                    } else {
                        unsupported += 1;
                        continue;
                    }
                }
                let remaining = &text[after..end];
                let phrases = [
                    (" did not acquire ", "acquired", false, "asserted", false),
                    (" never acquired ", "acquired", false, "asserted", false),
                    (" plans to acquire ", "acquired", true, "intention", true),
                    (" intends to acquire ", "acquired", true, "intention", true),
                    (" denied acquiring ", "acquired", false, "denial", false),
                    (" may acquire ", "acquired", true, "possibility", true),
                    (" acquired ", "acquired", true, "asserted", false),
                    (
                        " is a subsidiary of ",
                        "subsidiary_of",
                        true,
                        "asserted",
                        false,
                    ),
                    (" was renamed ", "renamed_to", true, "asserted", false),
                    (" links ", "links", true, "asserted", false),
                    (" does not link ", "links", false, "asserted", false),
                    (" is located in ", "located_in", true, "asserted", false),
                ];
                let mut parsed = None;
                let outer_modality = modality;
                let mut inner_modality = "asserted";
                for (phrase, predicate, polarity, inner, prospective) in phrases {
                    if let Some(tail) = remaining.strip_prefix(phrase) {
                        inner_modality = inner;
                        let object_start = end - tail.len();
                        let object = ms.iter().find(|m| m.span.start == object_start);
                        if let Some(object) = object {
                            let mut object_end = object.span.end;
                            if text[object_end..end].starts_with(" [id=") {
                                if let Some(close) = text[object_end..end].find(']') {
                                    object_end += close + 1;
                                } else {
                                    continue;
                                }
                            }
                            if let Some(scope) =
                                scope(field, text, object_end, &text[object_end..end], prospective)
                            {
                                parsed = Some((
                                    predicate,
                                    polarity,
                                    if modality == "asserted" {
                                        inner
                                    } else {
                                        modality
                                    },
                                    Some(object.local_id.clone()),
                                    None,
                                    scope,
                                ));
                            }
                        }
                        break;
                    }
                }
                if parsed.is_none() {
                    for (phrase, predicate) in [
                        (" employed ", "employee_count"),
                        (" measured ", "measurement"),
                    ] {
                        let Some(tail) = remaining.strip_prefix(phrase) else {
                            continue;
                        };
                        let mut words = tail.splitn(3, ' ');
                        let Some(value) = words.next() else {
                            continue;
                        };
                        let Some(unit) = words.next() else {
                            continue;
                        };
                        // A unit may be unknown; malformed numeric syntax must not become a quantity.
                        if canonical_quantity(value, "people").is_none() {
                            continue;
                        }
                        let rest = words.next().unwrap_or("");
                        let (context, temporal) = if predicate == "measurement" {
                            let Some(rest) = rest.strip_prefix("for ") else {
                                continue;
                            };
                            let Some((context, time)) = rest.rsplit_once(" in ") else {
                                continue;
                            };
                            (context.to_owned(), format!(" in {time}"))
                        } else {
                            (
                                "employment".into(),
                                if rest.is_empty() {
                                    String::new()
                                } else {
                                    format!(" {rest}")
                                },
                            )
                        };
                        let Some(scope) =
                            scope(field, text, end - temporal.len(), &temporal, false)
                        else {
                            continue;
                        };
                        let canonical = canonical_quantity(value, unit);
                        if value.is_empty() || value.len() > 32 || context.len() > 128 {
                            continue;
                        }
                        parsed = Some((
                            predicate,
                            true,
                            modality,
                            None,
                            Some(Literal {
                                value: value.into(),
                                unit: unit.into(),
                                canonical_value: canonical.as_ref().map(|v| v.0.clone()),
                                canonical_unit: canonical.map(|v| v.1),
                                context,
                            }),
                            scope,
                        ));
                        break;
                    }
                }
                if let Some((predicate, polarity, modality, object, literal, scope)) = parsed {
                    let span = Span::new(field, text, start, start + sentence.len())?;
                    let modality_stack = if outer_modality != "asserted" {
                        vec![outer_modality.to_string(), inner_modality.to_string()]
                    } else {
                        vec![modality.to_string()]
                    };
                    let local_id = stable_id(
                        "claim-span",
                        &(
                            &span,
                            &subject.local_id,
                            &object,
                            &literal,
                            predicate,
                            polarity,
                            modality,
                            &modality_stack,
                            &attribution,
                            &scope,
                        ),
                    )?;
                    claims.push(Claim {
                        local_id,
                        span,
                        subject: subject.local_id.clone(),
                        object,
                        literal,
                        predicate: predicate.into(),
                        polarity,
                        modality: modality.into(),
                        modality_stack,
                        attribution: attribution.clone(),
                        scope,
                        assertion_type: "reported_claim_candidate".into(),
                        verification: "unverified".into(),
                    });
                } else {
                    unsupported += 1;
                }
            }
        }
        Ok((claims, unsupported))
    }
}

pub struct RuleExtractor;
impl RuleExtractor {
    /// Offline comparator only; alias-first guesses must never become review decisions.
    pub fn alias_only(
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        config: &Config,
    ) -> Result<Interpretation> {
        Self::analyze(title, body, source, synthetic, config, true)
    }
    fn analyze(
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        config: &Config,
        alias_only: bool,
    ) -> Result<Interpretation> {
        let mentions = recognize(title, body, config)?;
        let (claims, unsupported_sentences) = RuleClaimExtractor.claims(title, body, &mentions)?;
        let mut result = Interpretation {
            mentions,
            claims,
            unsupported_sentences,
            ..Default::default()
        };
        result.candidates =
            super::resolve::generate(&result, source, synthetic, config, alias_only)?;
        result.validate(title, body)?;
        Ok(result)
    }
}
impl SemanticExtractor for RuleExtractor {
    fn identity(&self) -> (&'static str, &'static str) {
        (EXTRACTOR_ID, EXTRACTOR_VERSION)
    }
    fn extract(
        &self,
        title: &str,
        body: &str,
        source: &str,
        synthetic: bool,
        config: &Config,
    ) -> Result<Interpretation> {
        Self::analyze(title, body, source, synthetic, config, false)
    }
}
