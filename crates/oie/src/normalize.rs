use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::{
    config::{CollectorConfig, Source, TimestampFormat, validate_url},
    model::NormalizedDocument,
};

#[derive(Debug)]
struct ParseFailure(&'static str);
impl std::fmt::Display for ParseFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for ParseFailure {}
fn problem(code: &'static str) -> anyhow::Error {
    anyhow::Error::new(ParseFailure(code))
}
pub fn failure_code(error: &anyhow::Error) -> &'static str {
    error
        .downcast_ref::<ParseFailure>()
        .map_or("normalization_failed", |error| error.0)
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn clean(text: &str) -> String {
    text.nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn document(title: &str, body: &str, item_locator: String) -> Result<NormalizedDocument> {
    let title = clean(title);
    let body = clean(body);
    if title.is_empty() && body.is_empty() {
        return Err(problem("missing_required_fields"));
    }
    ensure!(
        !title.contains('\0') && !body.contains('\0'),
        "NUL is not supported in document text"
    );
    let content_sha256 = sha256(&serde_json::to_vec(&(1, &title, &body))?);
    Ok(NormalizedDocument {
        title,
        body,
        content_sha256,
        item_locator,
        source_item_key: None,
        reported_url: None,
        reported_published_at: None,
        reported_modified_at: None,
    })
}

fn reported_url(source: &Source, text: Option<&str>) -> Result<Option<String>> {
    text.map(|text| {
        let url = source.url.join(text).context("invalid item URL")?;
        validate_url(&url)?;
        Ok(url.to_string())
    })
    .transpose()
}

fn optional_text<'a>(value: &'a Value, pointer: &Option<String>) -> Result<Option<&'a str>> {
    match pointer.as_deref().and_then(|p| value.pointer(p)) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.contains('\0') => Ok(Some(text)),
        Some(_) => Err(problem("schema_changed")),
    }
}

fn timestamp(
    item: &Value,
    pointer: &Option<String>,
    format: TimestampFormat,
) -> Result<Option<DateTime<Utc>>> {
    match pointer.as_ref().and_then(|p| item.pointer(p)) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match format {
            TimestampFormat::Rfc3339 => value
                .as_str()
                .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
                .map(|d| Some(d.with_timezone(&Utc)))
                .ok_or_else(|| problem("invalid_timestamp")),
            TimestampFormat::UnixMilliseconds => value
                .as_i64()
                .and_then(DateTime::from_timestamp_millis)
                .map(Some)
                .ok_or_else(|| problem("invalid_timestamp")),
        },
    }
}

fn required_text<'a>(item: &'a Value, pointer: &str) -> Result<&'a str> {
    match item.pointer(pointer) {
        None | Some(Value::Null) => Err(problem("missing_required_fields")),
        Some(Value::String(text)) => Ok(text),
        Some(_) => Err(problem("schema_changed")),
    }
}

pub fn normalize(source: &Source, bytes: &[u8]) -> Result<Vec<NormalizedDocument>> {
    match &source.collector {
        CollectorConfig::Rss => {
            let channel = rss::Channel::read_from(bytes).map_err(|_| problem("invalid_rss"))?;
            channel
                .items()
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let mut doc = document(
                        item.title().unwrap_or(""),
                        item.content().or(item.description()).unwrap_or(""),
                        format!("/rss/channel/item/{index}"),
                    )?;
                    doc.source_item_key = item.guid().map(|id| id.value().to_owned());
                    doc.reported_url = reported_url(source, item.link())?;
                    doc.reported_published_at = item
                        .pub_date()
                        .map(|date| {
                            DateTime::parse_from_rfc2822(date)
                                .map(|d| d.with_timezone(&Utc))
                                .map_err(|_| problem("invalid_timestamp"))
                        })
                        .transpose()?;
                    Ok(doc)
                })
                .collect()
        }
        CollectorConfig::Json {
            items_pointer,
            title_pointer,
            body_pointer,
            id_pointer,
            url_pointer,
            published_at_pointer,
            modified_at_pointer,
            timestamp_format,
        } => {
            let root: Value =
                serde_json::from_slice(bytes).map_err(|_| problem("malformed_json"))?;
            let items = root
                .pointer(items_pointer)
                .and_then(Value::as_array)
                .ok_or_else(|| problem("schema_changed"))?;
            items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let title = required_text(item, title_pointer)?;
                    let body = required_text(item, body_pointer)?;
                    let mut doc = document(title, body, format!("{items_pointer}/{index}"))?;
                    doc.source_item_key = match id_pointer.as_deref().and_then(|p| item.pointer(p))
                    {
                        None | Some(Value::Null) => None,
                        Some(Value::String(id)) if !id.contains('\0') => Some(id.clone()),
                        Some(Value::Number(id)) => Some(id.to_string()),
                        Some(_) => return Err(problem("schema_changed")),
                    };
                    doc.reported_url = reported_url(source, optional_text(item, url_pointer)?)?;
                    doc.reported_published_at =
                        timestamp(item, published_at_pointer, *timestamp_format)?;
                    doc.reported_modified_at =
                        timestamp(item, modified_at_pointer, *timestamp_format)?;
                    Ok(doc)
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Registry;

    fn sources() -> Vec<Source> {
        toml::from_str::<Registry>(include_str!("../../../config/sources.example.toml"))
            .unwrap()
            .sources
    }

    #[test]
    fn two_formats_share_content_identity_but_keep_attribution_fields() {
        let sources = sources();
        let rss = normalize(&sources[0], include_bytes!("../tests/fixtures/rss.xml")).unwrap();
        let json = normalize(&sources[1], include_bytes!("../tests/fixtures/api.json")).unwrap();
        assert_eq!(rss.len(), 2);
        assert_eq!(json.len(), 2);
        assert_eq!(rss[0].content_sha256, json[0].content_sha256);
        assert_ne!(rss[0].source_item_key, json[0].source_item_key);
        assert_eq!(rss[0].reported_published_at, json[0].reported_published_at);
        assert!(json[1].reported_published_at.is_none());
        assert_eq!(json[0].item_locator, "/items/0");
    }

    #[test]
    fn normalization_is_stable_and_framed() {
        let a = document(" Café  ", "one\n two", "0".into()).unwrap();
        let b = document("Cafe\u{301}", "one two", "1".into()).unwrap();
        assert_eq!(a.content_sha256, b.content_sha256);
        assert_ne!(
            document("a", "bc", "0".into()).unwrap().content_sha256,
            document("ab", "c", "0".into()).unwrap().content_sha256
        );
        assert_ne!(
            a.content_sha256,
            document("Café", "changed", "0".into())
                .unwrap()
                .content_sha256
        );
        assert!(document(" ", "\n", "0".into()).is_err());
    }

    #[test]
    fn configurable_root_array_preserves_missing_times_and_numeric_ids() {
        let mut source = sources().remove(1);
        if let CollectorConfig::Json { items_pointer, .. } = &mut source.collector {
            *items_pointer = String::new();
        }
        let parsed = normalize(
            &source,
            br#"[{"title":"Root array","body":"Public fixture","id":42,"url":"/relative"}]"#,
        )
        .unwrap();
        assert_eq!(parsed[0].item_locator, "/0");
        assert_eq!(parsed[0].source_item_key.as_deref(), Some("42"));
        assert_eq!(
            parsed[0].reported_url.as_deref(),
            Some("http://127.0.0.1:8090/relative")
        );
        assert!(parsed[0].reported_published_at.is_none());
        assert!(parsed[0].reported_modified_at.is_none());
    }

    #[test]
    fn reviewed_integrations_validate_and_epoch_milliseconds_are_explicit() {
        let registry: Registry =
            toml::from_str(include_str!("../../../config/sources.live.toml")).unwrap();
        registry.validate().unwrap();
        assert_eq!(registry.sources.len(), 3);
        assert!(
            registry
                .sources
                .iter()
                .all(|s| !s.enabled && s.policy.reviewed_at.is_some())
        );
        let parsed = normalize(
            &registry.sources[0],
            include_bytes!("../tests/fixtures/geojson.json"),
        )
        .unwrap();
        assert!(
            parsed[0].reported_published_at.is_none(),
            "event time must not become publication time"
        );
        assert_eq!(
            parsed[0].reported_modified_at.unwrap().timestamp_millis(),
            1_700_000_001_000
        );
        assert_eq!(
            failure_code(
                &normalize(
                    &registry.sources[0],
                    br#"{"features":[{"properties":{"title":"T","place":null}}]}"#
                )
                .unwrap_err()
            ),
            "missing_required_fields"
        );
        assert_eq!(
            failure_code(&normalize(&registry.sources[0], br#"{"features":{}}"#).unwrap_err()),
            "schema_changed"
        );
    }

    #[test]
    fn malformed_and_partially_invalid_batches_fail_as_a_whole() {
        let sources = sources();
        assert!(normalize(&sources[0], b"<rss>broken").is_err());
        assert!(normalize(&sources[1], b"not json").is_err());
        assert!(
            normalize(
                &sources[1],
                include_bytes!("../tests/fixtures/invalid_batch.json")
            )
            .is_err()
        );
        assert!(
            normalize(
                &sources[1],
                br#"{"items":[{"title":"T","body":"B","published_at":"invalid"}]}"#
            )
            .is_err()
        );
        assert!(normalize(&sources[1], br#"{"items":{}}"#).is_err());
    }
}
