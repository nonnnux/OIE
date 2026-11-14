use crate::common::{FixtureServer, Reply};
use anyhow::Result;
use chrono::Utc;
use oie::{collector::HttpCollector, config::HttpSettings, discovery::Scope};
pub fn http() -> HttpCollector {
    HttpCollector::new(
        "OIE/0.1 discovery-fixture",
        HttpSettings {
            timeout_ms: 2000,
            max_attempts: 2,
            max_rate_wait_ms: 5000,
            max_retry_wait_secs: 2,
            allow_loopback_fixtures: true,
            ..Default::default()
        },
    )
    .unwrap()
}
pub fn scope(server: &FixtureServer, baseline: bool) -> Scope {
    Scope {
        seeds: vec![server.url("/index.html")],
        allowed_prefixes: vec![server.url("/")],
        public_access: true,
        inspection_license_basis: "CC0 authored local fixtures; discovery inspection only".into(),
        access_review: "Loopback fixture scope, no external access or collection activation".into(),
        reviewed_at: Utc::now(),
        expires_at: Utc::now() + chrono::Duration::hours(1),
        max_depth: 3,
        max_requests: 100,
        max_jobs: 50,
        min_interval_ms: 0,
        fixture: true,
        directory_sitemap_only: baseline,
    }
}
pub fn rss(title: &str, body: &str) -> Vec<u8> {
    format!("<rss version=\"2.0\"><channel><title>CC0 source</title><link>https://example.org/</link><description>Authored fixture</description><item><title>{title}</title><description>{body}</description><pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate></item></channel></rss>").into_bytes()
}
pub fn setup(server: &FixtureServer) -> Result<()> {
    server.set(
        "/robots.txt",
        vec![
            Reply::new(200, "User-agent: *\nDisallow: /denied.xml\n")
                .header("content-type", "text/plain"),
        ],
    );
    server.set("/index.html",vec![Reply::new(200,r#"<!doctype html><html><head><link rel="alternate" type="application/rss+xml" href="/feed.xml"><link rel="alternate" type="application/rss+xml" href="/feed.xml#duplicate"><link rel="alternate" type="application/rss+xml" href="/mirror.xml"><link rel="service-desc" type="application/json" href="/openapi.json"></head><body><a href="/sitemap.xml">map</a><a href="/catalog.json">catalog</a><a href="/directory/feed-c.xml">directory</a><a href="http://10.0.0.1/private">private</a><a href="https://earthquake.usgs.gov/earthquakes/feed/v1.0/summary/all_day.geojson">known published public URL, outside fixture scope</a><a href="https://unseen-domain.example/catalog.json">unseen uninspected domain</a></body></html>"#).header("content-type","text/html")]);
    for p in ["/feed.xml", "/mirror.xml"] {
        server.set(
            p,
            vec![
                Reply::new(
                    200,
                    rss(
                        "CC0 fixture notice",
                        "Juniper Institute purchased Cedar Foundation.",
                    ),
                )
                .header("content-type", "application/rss+xml"),
            ],
        );
    }
    server.set(
        "/directory/feed-c.xml",
        vec![
            Reply::new(
                200,
                rss("CC0 second notice", "한빛 연구소는 새봄 재단을 인수했다."),
            )
            .header("content-type", "application/rss+xml"),
        ],
    );
    server.set("/sitemap.xml",vec![Reply::new(200,format!("<urlset><url><loc>{}</loc></url><url><loc>{}</loc></url><url><loc>{}</loc></url><url><loc>{}</loc></url></urlset>",server.url("/feed-b.atom"),server.url("/misleading.xml"),server.url("/missing.xml"),server.url("/denied.xml"))).header("content-type","application/xml")]);
    server.set("/feed-b.atom",vec![Reply::new(200,r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>CC0 event notices</title><entry><title>Fictional event</title></entry></feed>"#).header("content-type","application/atom+xml")]);
    server.set("/catalog.json",vec![Reply::new(200,r#"{"dataset":[{"title":"Fictional open dataset","distribution":[{"format":"application/json","accessURL":"/api/records"}]}]}"#).header("content-type","application/json")]);
    server.set("/openapi.json",vec![Reply::new(200,r#"{"openapi":"3.0.0","info":{"title":"CC0 documented API"},"paths":{"/api/records":{"get":{}},"/api/private":{"get":{"security":[{"apiKey":[]}]}}}}"#).header("content-type","application/json")]);
    server.set(
        "/api/records",
        vec![
            Reply::new(200, r#"{"items":[{"id":"1","title":"CC0 public data"}]}"#)
                .header("content-type", "application/json"),
        ],
    );
    server.set(
        "/api/private",
        vec![Reply::new(401, "authentication required")],
    );
    server.set(
        "/misleading.xml",
        vec![
            Reply::new(
                200,
                "<html><title>Official reliable RSS feed</title><p>Not a feed.</p></html>",
            )
            .header("content-type", "text/html"),
        ],
    );
    server.set("/missing.xml", vec![Reply::new(404, "missing")]);
    server.set(
        "/denied.xml",
        vec![Reply::new(
            200,
            rss("Must never be requested", "robots denied"),
        )],
    );
    Ok(())
}
