use anyhow::Result;
use oie::discovery::{canonical, parse::inspect};
use url::Url;
#[test]
fn canonicalization_and_policy_links_do_not_disclose_or_probe_private_targets() -> Result<()> {
    assert_eq!(
        canonical("https://EXAMPLE.org:443/data#fragment", false)?.as_str(),
        "https://example.org/data"
    );
    for url in [
        "http://127.0.0.1/a",
        "http://10.0.0.1/feed",
        "https://host.test/a?access_token=secret",
        "https://a:b@host.test/",
        "https://host.test/pub/%2e%2e%2fprivate",
        "https://host.test/profile/alice",
    ] {
        assert!(canonical(url, false).is_err(), "{url}");
    }
    let u = Url::parse("https://host.test/directory/")?;
    let body=br#"<!DOCTYPE html><html><head><link rel="alternate" type="application/rss+xml" href="../feed.xml#section"></head><body><a href="http://127.0.0.1/secret">bad</a></body></html>"#;
    let full = inspect(&u, body, "text/html", false, false, false)?;
    assert_eq!(full.references.len(), 1);
    assert_eq!(
        full.references[0].url.as_str(),
        "https://host.test/feed.xml"
    );
    assert!(
        inspect(&u, body, "text/html", false, false, true)?
            .references
            .is_empty()
    );
    Ok(())
}
#[test]
fn rss_atom_sitemap_catalog_openapi_and_misleading_metadata() -> Result<()> {
    let u = Url::parse("https://host.test/index")?;
    let rss=br#"<rss version="2.0"><channel><title>Fixture</title><link>https://host.test/</link><description>CC0</description><item><title>Note</title><description>Evidence.</description></item></channel></rss>"#;
    let r = inspect(&u, rss, "application/rss+xml", false, false, false)?;
    assert!(r.valid_source);
    assert_eq!(r.preview_hashes.unwrap().len(), 1);
    let atom=br#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Fixture Atom</title><entry><title>News</title></entry></feed>"#;
    assert!(inspect(&u, atom, "application/atom+xml", false, false, false)?.valid_source);
    assert!(
        inspect(
            &u,
            b"<feed><title>misleading</title></feed>",
            "application/xml",
            false,
            false,
            false
        )
        .is_err()
    );
    assert!(
        inspect(
            &u,
            b"<!DOCTYPE rss [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><rss>&x;</rss>",
            "application/xml",
            false,
            false,
            false
        )
        .is_err()
    );
    assert!(
        inspect(
            &u,
            b"<rss><channel></rss>",
            "application/xml",
            false,
            false,
            false
        )
        .is_err()
    );
    let map=br#"<urlset><url><loc>https://host.test/feed.xml?format=rss&amp;lang=en</loc></url></urlset>"#;
    assert_eq!(
        inspect(&u, map, "application/xml", false, false, false)?
            .references
            .len(),
        1
    );
    let api =
        br#"{"openapi":"3.0.0","paths":{"/records":{"get":{}}},"info":{"title":"Published API"}}"#;
    assert!(
        inspect(&u, api, "application/json", false, false, false)?.references[0].documented_json
    );
    let restricted = br#"{"openapi":"3.0.0","security":[{"key":[]}],"paths":{"/private":{"get":{}},"/null-security":{"get":{"security":null}},"/items/{id}":{"get":{"security":[]}},"/public":{"get":{"security":[]}}}}"#;
    let references = inspect(&u, restricted, "application/json", false, false, false)?.references;
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].url.path(), "/public");
    assert!(
        !inspect(
            &u,
            br#"{"error":"not found"}"#,
            "application/json",
            true,
            false,
            false
        )?
        .valid_source
    );
    assert!(
        !inspect(
            &u,
            br#"{"items":[]}"#,
            "application/json",
            false,
            false,
            false
        )?
        .valid_source
    );
    assert!(
        inspect(
            &u,
            br#"{"items":[]}"#,
            "application/json",
            true,
            false,
            false
        )?
        .valid_source
    );
    assert!(
        !inspect(
            &u,
            b"<html><title>Official RSS</title></html>",
            "text/html",
            false,
            false,
            false
        )?
        .valid_source
    );
    let dcat =
        br#"{"dataset":[{"distribution":[{"accessURL":"/records","format":"application/json"}]}]}"#;
    assert!(
        inspect(&u, dcat, "application/json", false, false, false)?.references[0].documented_json
    );
    Ok(())
}
