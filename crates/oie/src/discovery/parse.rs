//! Bounded structural metadata parser. XML entities/DTDs never execute; hints are not policy grants.
use super::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::UnicodeNormalization;
#[derive(Clone, Serialize, Deserialize)]
pub struct Reference {
    pub url: Url,
    pub relation: String,
    pub documented_json: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Inspection {
    pub kind: String,
    pub valid_source: bool,
    pub references: Vec<Reference>,
    pub metadata: Value,
    pub preview_hashes: Option<Vec<String>>,
    pub preview_text: Option<String>,
}
#[derive(Debug)]
struct Tag {
    name: String,
    attrs: BTreeMap<String, String>,
    start: usize,
    end: usize,
    closing: bool,
}
fn decode(s: &str) -> Result<String> {
    let mut result = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        result.push_str(&rest[..at]);
        let Some(end) = rest[at..].find(';') else {
            anyhow::bail!("invalid escaped metadata");
        };
        let entity = &rest[at + 1..at + end];
        let c = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = if let Some(n) = entity.strip_prefix("#x") {
                    u32::from_str_radix(n, 16).ok()
                } else {
                    entity.strip_prefix('#').and_then(|s| s.parse().ok())
                };
                number
                    .and_then(char::from_u32)
                    .filter(|c| !c.is_control())
                    .ok_or_else(|| anyhow::anyhow!("unsupported metadata entity"))?
            }
        };
        result.push(c);
        rest = &rest[at + end + 1..];
    }
    result.push_str(rest);
    Ok(result)
}
fn tags(text: &str, xml: bool) -> Result<Vec<Tag>> {
    ensure!(text.len() <= 1024 * 1024, "inspection text limit");
    ensure!(
        !text.to_ascii_lowercase().contains("<!entity")
            && !text.to_ascii_lowercase().contains("<!doctype"),
        "DTD/entity inspection is unsupported"
    );
    let mut result = vec![];
    let mut at = 0;
    let mut stack = Vec::<String>::new();
    while let Some(relative) = text[at..].find('<') {
        let start = at + relative;
        if text[start..].starts_with("<!--") {
            at = start
                + 4
                + text[start + 4..]
                    .find("-->")
                    .ok_or_else(|| anyhow::anyhow!("unclosed comment"))?
                + 3;
            continue;
        }
        if text[start..].starts_with("<![CDATA[") {
            at = start
                + 9
                + text[start + 9..]
                    .find("]]>")
                    .ok_or_else(|| anyhow::anyhow!("unclosed cdata"))?
                + 3;
            continue;
        }
        let mut quote = None;
        let mut end = None;
        for (i, c) in text[start + 1..].char_indices() {
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
            } else if c == '\'' || c == '"' {
                quote = Some(c);
            } else if c == '>' {
                end = Some(start + 1 + i + 1);
                break;
            }
        }
        let end = end.ok_or_else(|| anyhow::anyhow!("unclosed metadata tag"))?;
        let raw = &text[start + 1..end - 1];
        at = end;
        if raw.starts_with('?') {
            continue;
        }
        let closing = raw.starts_with('/');
        let self_close = raw.ends_with('/');
        let raw = raw.trim_matches('/').trim();
        let name_end = raw.find(char::is_whitespace).unwrap_or(raw.len());
        let name = raw[..name_end].to_ascii_lowercase();
        ensure!(
            !name.is_empty() && name.len() <= 100,
            "invalid metadata tag"
        );
        let mut attrs = BTreeMap::new();
        let mut rest = raw[name_end..].trim();
        while !rest.is_empty() {
            let key_end = rest
                .find(|c: char| c.is_whitespace() || c == '=')
                .unwrap_or(rest.len());
            let key = rest[..key_end].to_ascii_lowercase();
            rest = rest[key_end..].trim_start();
            if !rest.starts_with('=') {
                if xml {
                    anyhow::bail!("unquoted XML attribute");
                }
                break;
            }
            rest = rest[1..].trim_start();
            let Some(q) = rest.chars().next() else {
                anyhow::bail!("missing metadata attribute");
            };
            let value = if q == '\'' || q == '"' {
                let n = rest[1..]
                    .find(q)
                    .ok_or_else(|| anyhow::anyhow!("unclosed attribute"))?;
                let v = &rest[1..n + 1];
                rest = &rest[n + 2..];
                v
            } else {
                ensure!(!xml, "XML attributes must be quoted");
                let n = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let v = &rest[..n];
                rest = &rest[n..];
                v
            };
            ensure!(
                attrs.len() < 64 && value.len() <= 4096,
                "metadata attribute limit"
            );
            attrs.insert(key, decode(value)?);
            rest = rest.trim_start();
        }
        if xml {
            if closing {
                ensure!(stack.pop().as_deref() == Some(&name), "unbalanced XML");
            } else if !self_close {
                stack.push(name.clone());
                ensure!(stack.len() <= 64, "XML depth limit");
            }
        }
        result.push(Tag {
            name,
            attrs,
            start,
            end,
            closing,
        });
        ensure!(result.len() <= 10000, "metadata tag limit");
    }
    ensure!(!xml || stack.is_empty(), "unclosed XML elements");
    Ok(result)
}
fn content<'a>(text: &'a str, all: &[Tag], name: &str) -> Vec<&'a str> {
    all.iter()
        .filter(|t| t.name == name && !t.closing)
        .filter_map(|t| {
            all.iter()
                .find(|x| x.start >= t.end && x.name == name && x.closing)
                .map(|close| &text[t.end..close.start])
        })
        .take(256)
        .collect()
}
fn add(
    refs: &mut Vec<Reference>,
    base: &Url,
    value: &str,
    relation: &str,
    documented_json: bool,
    fixture: bool,
) {
    if refs.len() >= 256 {
        return;
    }
    if let Ok(joined) = base.join(value.trim())
        && let Ok(url) = canonical(joined.as_str(), fixture)
        && !refs.iter().any(|r| r.url == url && r.relation == relation)
    {
        refs.push(Reference {
            url,
            relation: relation.into(),
            documented_json,
        });
    }
}
pub fn inspect(
    url: &Url,
    body: &[u8],
    content_type: &str,
    documented_json: bool,
    fixture: bool,
    baseline: bool,
) -> Result<Inspection> {
    ensure!(body.len() <= 1024 * 1024, "inspection body limit");
    let text = std::str::from_utf8(body)?;
    let trimmed = text.trim_start();
    let mut refs = vec![];
    let mut kind = "unsupported";
    let mut valid = false;
    let mut metadata = json!({"reported_identity":null,"license_review":"pending","independence":"unknown","format_declared":content_type,"known_fields":[]});
    metadata["inspector_method"] = json!("oie.discovery_structural");
    metadata["inspector_version"] = json!("0.1.0");
    metadata["preview_representation"] = json!(
        "normalized RSS content/description excerpts, at most four times 2000 characters; offsets are preview UTF-8 bytes, not raw XML bytes"
    );
    let mut hashes = None;
    let mut preview = None;
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let data: Value = serde_json::from_slice(body)?;
        if data.get("openapi").is_some() {
            kind = "openapi_document";
            metadata["reported_identity"] = data["info"]["title"].clone();
            metadata["reported_license"] = data["info"]["license"].clone();
            let server = data["servers"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|v| v["url"].as_str())
                .and_then(|s| url.join(s).ok())
                .unwrap_or_else(|| url.clone());
            if let Some(paths) = data["paths"].as_object() {
                for (path, ops) in paths.iter().take(256) {
                    let security = ops["get"].get("security").or_else(|| data.get("security"));
                    if ops.get("get").is_some()
                        && !path.contains(['{', '}'])
                        && security.is_none_or(|s| s.as_array().is_some_and(Vec::is_empty))
                    {
                        add(
                            &mut refs,
                            &server,
                            path,
                            "documented_json_api",
                            true,
                            fixture,
                        );
                    }
                }
            }
        } else {
            let datasets = data
                .get("dataset")
                .and_then(Value::as_array)
                .or_else(|| data.pointer("/result/results").and_then(Value::as_array));
            if let Some(datasets) = datasets {
                kind = "data_catalog";
                for dataset in datasets.iter().take(128) {
                    if let Some(distributions) = dataset
                        .get("distribution")
                        .or_else(|| dataset.get("resources"))
                        .and_then(Value::as_array)
                    {
                        for d in distributions.iter().take(32) {
                            if let Some(link) = d
                                .get("accessURL")
                                .or_else(|| d.get("downloadURL"))
                                .or_else(|| d.get("url"))
                                .and_then(Value::as_str)
                            {
                                let format = d
                                    .get("format")
                                    .or_else(|| d.get("mediaType"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_ascii_lowercase();
                                add(
                                    &mut refs,
                                    url,
                                    link,
                                    "catalog_distribution",
                                    format.contains("json"),
                                    fixture,
                                );
                            }
                        }
                    }
                }
            } else if documented_json
                && !data.is_null()
                && data.get("error").is_none()
                && data.get("errors").is_none()
            {
                kind = "documented_json_api";
                valid = true;
            }
            if let Some(object) = data.as_object() {
                metadata["known_fields"] = json!(object.keys().take(64).collect::<Vec<_>>());
            }
        }
    } else if trimmed.starts_with('<') {
        let lower = trimmed.to_ascii_lowercase();
        let xml = !(content_type.contains("html")
            || lower.starts_with("<html")
            || lower.starts_with("<!doctype html"));
        // HTML doctype declares formatting only. XML DTDs remain forbidden.

        let html_text = if !xml {
            text.replace("<!doctype html>", "")
                .replace("<!DOCTYPE html>", "")
        } else {
            String::new()
        };
        let input = if xml { text } else { &html_text };
        let all = tags(input, xml)?;
        let root = all
            .iter()
            .find(|t| !t.closing)
            .map(|t| t.name.as_str())
            .unwrap_or("");
        match root {
            "rss" => {
                let channel = rss::Channel::read_from(body)?;
                ensure!(!channel.title().trim().is_empty(), "feed title missing");
                kind = "rss";
                valid = true;
                metadata["reported_identity"] =
                    json!(channel.title().chars().take(256).collect::<String>());
                metadata["known_fields"] = json!([
                    "channel.title",
                    "channel.link",
                    "item.title",
                    "item.description_or_content",
                    "item.pubDate"
                ]);
                let mut h = vec![];
                let mut dates = vec![];
                let mut texts = vec![];
                for item in channel.items().iter().take(20) {
                    let title = item.title().unwrap_or("");
                    let body = item.content().or(item.description()).unwrap_or("");
                    let title = title
                        .nfc()
                        .collect::<String>()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let body = body
                        .nfc()
                        .collect::<String>()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    h.push(crate::normalize::sha256(&serde_json::to_vec(&(
                        1, &title, &body,
                    ))?));
                    if texts.len() < 4 {
                        texts.push(body.chars().take(2000).collect::<String>());
                    }
                    if let Some(date) = item
                        .pub_date()
                        .and_then(|d| chrono::DateTime::parse_from_rfc2822(d).ok())
                    {
                        dates.push(date.timestamp());
                    }
                }
                dates.sort();
                dates.dedup();
                if dates.len() >= 2 {
                    let mut gaps = dates.windows(2).map(|p| p[1] - p[0]).collect::<Vec<_>>();
                    gaps.sort();
                    metadata["reported_item_interval_median_seconds"] = json!(gaps[gaps.len() / 2]);
                }
                metadata["last_reported_item_unix"] = json!(dates.last());
                metadata["stale_by_reported_time"] = json!(
                    dates
                        .last()
                        .map(|d| chrono::Utc::now().timestamp() - d > 31536000)
                );
                hashes = Some(h);
                preview = Some(texts.join("\n"));
            }
            "feed" => {
                ensure!(
                    all.first().is_some_and(|t| t
                        .attrs
                        .get("xmlns")
                        .is_some_and(|v| v == "http://www.w3.org/2005/Atom")),
                    "Atom namespace missing"
                );
                kind = "atom";
                valid = !content(input, &all, "title").is_empty();
                metadata["reported_identity"] = json!(
                    content(input, &all, "title")
                        .first()
                        .map(|v| decode(v).ok())
                );
            }
            "urlset" | "sitemapindex" => {
                kind = "sitemap";
                for loc in content(input, &all, "loc") {
                    add(
                        &mut refs,
                        url,
                        &decode(loc)?,
                        "sitemap_reference",
                        false,
                        fixture,
                    );
                }
            }
            _ => {
                kind = "html_directory";
            }
        }
        for tag in &all {
            if tag.closing {
                continue;
            }
            if tag.name.rsplit(':').next() == Some("link") {
                let rel = tag.attrs.get("rel").map(String::as_str).unwrap_or("");
                let ty = tag.attrs.get("type").map(String::as_str).unwrap_or("");
                if let Some(href) = tag.attrs.get("href") {
                    if !baseline
                        && (rel == "alternate" && (ty.contains("rss") || ty.contains("atom")))
                    {
                        add(&mut refs, url, href, "feed_autodiscovery", false, fixture);
                    } else if rel == "sitemap" {
                        add(&mut refs, url, href, "sitemap_reference", false, fixture);
                    } else if !baseline && ["describedby", "service-desc", "related"].contains(&rel)
                    {
                        add(
                            &mut refs,
                            url,
                            href,
                            "machine_metadata",
                            ty.contains("json"),
                            fixture,
                        );
                    }
                }
            }
            if tag.name == "a"
                && let Some(href) = tag.attrs.get("href")
            {
                add(&mut refs, url, href, "directory_reference", false, fixture);
            }
        }
    }
    if baseline {
        refs.retain(|r| {
            matches!(
                r.relation.as_str(),
                "directory_reference" | "sitemap_reference"
            )
        });
    }
    let unique = refs
        .iter()
        .map(|r| r.url.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    metadata["published_reference_count"] = json!(unique);
    metadata["validity_semantics"] = json!(
        "structural endpoint candidate, not reliability, legal permission or independent information"
    );
    Ok(Inspection {
        kind: kind.into(),
        valid_source: valid,
        references: refs,
        metadata,
        preview_hashes: hashes,
        preview_text: preview,
    })
}
