# Reviewed public-source integrations

Review date: **2026-10-28 UTC**. Registry: [sources.live.toml](../config/sources.live.toml).
All entries are disabled by default. Explicit `live-smoke --allow-live` performs
one pass after dated policy review; ordinary tests/CI never contact these sites.
A review records available evidence and operator choices, not a guarantee that
terms/robots will remain unchanged.

| Stable source ID | Domain / official interface | Observed content status | Operator origin gap / polling / freshness |
|---|---|---|---|
| `usgs-earthquakes-day` | Environment; [USGS GeoJSON day summary](https://earthquake.usgs.gov/earthquakes/feed/v1.0/summary/all_day.geojson) | 200, parsed JSON | 3 seconds / 5 minutes / 15 minutes |
| `nist-news` | Science and standards; [NIST news RSS](https://www.nist.gov/news-events/news/rss.xml) | 200, parsed RSS | 3 seconds / 1 hour / 3 hours |
| `federal-reserve-press` | Economics; [Federal Reserve Board press RSS](https://www.federalreserve.gov/feeds/press_all.xml) | 200, parsed RSS | 3 seconds / 1 hour / 3 hours |

These are three independent publishing organizations and domains, rather than
three endpoints on one publisher. This does not establish independent verification
of every reported claim.

## Access, frequency and licensing

**USGS.** The [official GeoJSON documentation](https://earthquake.usgs.gov/earthquakes/feed/v1.0/geojson.php)
describes the programmatic summary schema and says it updates every minute.
The [USGS cache explanation](https://www.usgs.gov/faqs/how-quickly-earthquake-information-posted-usgs-website-and-sent-out-earthquake-notification)
also describes one-minute caching of summaries covering seven days or less.
No numeric client request quota was found on these reviewed pages. Five-minute
polling and a three-second request gap are conservative **operator settings**, not
a claimed official quota. [USGS copyrights and credits](https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits)
describe USGS-produced material as US public domain, with third-party exceptions
and credit expectations. Preserve credits; do not assume every linked image or
third-party dataset is unrestricted.

**NIST.** The [official RSS listing](https://www.nist.gov/coo/nist-rss-feeds) links
the news endpoint for public subscription. No numeric quota or fixed publication
cadence was found; news is event-driven. Hourly polling, three-second spacing and
a three-hour collection expectation are operator settings.
[Copyrights and disclaimers](https://www.nist.gov/copyrights-disclaimers) permit
copying public information except material marked copyrighted and request proper
credit. Marked/third-party materials retain restrictions. The collector does not
fetch linked articles, images or author profiles.

**Federal Reserve Board.** The [official feed listing](https://www.federalreserve.gov/feeds/feeds.htm)
offers the press feed for public subscription. No numeric quota or fixed update
SLA was found for this aggregate feed. Hourly polling and the same three-second
gap are operator choices. The [Board disclaimer](https://www.federalreserve.gov/disclaimer.htm)
generally places Board information in the US public domain unless indicated
otherwise; non-Board materials and seals have exceptions. Credit the Board and
review restrictions before redistribution. No linked pages are fetched.

Every content request in the smoke pass returned 200 without authentication.
Runtime robots checks used the exact endpoint origin and OIE user agent:

| Origin robots request | Actual final-pass result | Handling |
|---|---|---|
| `https://earthquake.usgs.gov/robots.txt` | 404, complete body | Absent policy under the documented 404/410 rule |
| `https://www.nist.gov/robots.txt` | 200, complete body | Matching rules permit the feed; no applicable restrictive crawl delay |
| `https://www.federalreserve.gov/robots.txt` | 404, complete body | Absent policy under the same rule; not explicit permission |

Status, timestamps, peers, body sizes and SHA-256 values are in
[live database metadata](validation/phase15/live-database-final.json). Raw responses
are retained in the dedicated local validation DB, not copied into the repository.
Robots and content requests consumed the persistent budget; all origins observed
at least three seconds of spacing after robots. Recheck robots/terms on future
collection. Authentication failures, redirects and explicit restrictions fail closed.

## Parsing and identity assumptions

* USGS: `/features` must be an array. `/properties/title` and `/properties/place`
  must be strings. `/id` is the source event key, `/properties/url` the reported
  link. `/properties/updated` is optional integer Unix milliseconds. USGS
  `/properties/time` is **event origin time**, so it is preserved only in the raw
  response; publication time remains null. Missing required fields or changed
  shape fail the batch; no fallback invents text, publication time or event time.
* RSS: title, content/description, GUID, link and optional RFC 2822 `pubDate`.
  Markup stays untrusted text. Summary scope is publisher-controlled; full article
  coverage is not inferred.
* Content identity stays normalization v1: title/body, not source ID, URL, event
  key or timestamp. The final USGS pass observed 201 items but 191 distinct
  title/body contents. All 201 keys/positions remain in evidence. This does **not**
  claim 191 distinct earthquakes or equate identical summaries with one event.
  Event/entity resolution remains outside this phase.

The final pass (13:57:13–13:57:27 UTC) observed 261 items, inserted 251 canonical
documents and retained 261 evidence records and six complete HTTP archives.
See [smoke output](validation/phase15/live-final.jsonl). An earlier exploratory
pass and its original snapshots were retained separately; its USGS time mapping
was corrected before this final pass. See the [report](validation/phase15/REPORT.md).
These bounded observations establish compatibility at that time, not completeness
or uptime.

## Collection scope and retention

Only the configured feed and its origin's robots resource are fetched. No login,
cookie harvesting, linked-page crawling or content execution occurs. Normalized
records omit author/profile fields; titles, summaries and raw bytes can still
contain names, locations and third-party text. Review necessity before enabling.

The implementation preserves raw/observation history indefinitely and has no
automatic deletion. Before sustained use, define lawful retention duration, raw
DB roles, backups, encryption, storage budgets and a reviewed deletion process.
Do not expose the development API or redistribute raw archives as a public dataset
without a separate rights/privacy review.
