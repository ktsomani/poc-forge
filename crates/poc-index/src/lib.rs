use anyhow::{Context, Result, bail, ensure};
use futures::{StreamExt, stream};
use poc_core::{CrawlConfig, DocChunk, IndexStats, ScoredChunk, sha256};
use reqwest::{StatusCode, header::HeaderMap};
use scraper::{Html, Selector};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::{BufWriter, Write},
    net::IpAddr,
    path::Path,
    sync::Arc,
};
use tantivy::{
    Index, TantivyDocument,
    collector::TopDocs,
    query::QueryParser,
    schema::{STORED, Schema, TEXT, Value},
};
use tokio::sync::{Mutex, OnceCell};
use url::Url;

const USER_AGENT: &str = "poc-forge";

pub fn validate_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            !(a == 0
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_multicast()
                || a >= 240
                || (a == 100 && (64..=127).contains(&b))
                || (a == 198 && matches!(b, 18 | 19)))
        }
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return validate_ip(IpAddr::V4(mapped));
            }
            // Only permit global-unicast space, excluding protocol and tunnel ranges.
            let [first, second, a, b, c, d, ..] = ip.segments();
            // DNS64 can synthesize this well-known NAT64 prefix for public IPv4.
            if [first, second, a, b, c, d] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let embedded = std::net::Ipv4Addr::from(ip.to_bits() as u32);
                return validate_ip(IpAddr::V4(embedded));
            }
            (first & 0xe000) == 0x2000
                && first != 0x2002
                && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
        }
    }
}

pub fn is_technical(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    let segments: Vec<_> = path.trim_matches('/').split('/').collect();
    if path.contains('%')
        || segments.iter().any(|part| {
            matches!(
                *part,
                "blog" | "pricing" | "about" | "careers" | "customers"
            )
        })
    {
        return false;
    }
    let file = segments.last().copied().unwrap_or_default();
    if url.host_str() == Some("raw.githubusercontent.com") {
        return segments.len() >= 4
            && matches!(
                file,
                "readme.md" | "pyproject.toml" | "package.json" | "cargo.toml"
            );
    }
    is_mcp_url(url)
        || matches!(
            segments.first().copied(),
            Some("docs" | "api" | "reference" | "sdk" | "developers")
        )
        || matches!(
            file,
            "llms.txt"
                | "llms-full.txt"
                | "openapi.json"
                | "openapi.yaml"
                | "openapi.yml"
                | "swagger.json"
                | "swagger.yaml"
                | "swagger.yml"
        )
}

pub struct Page {
    pub url: Url,
    pub body: String,
    html: bool,
}

struct Reply {
    status: StatusCode,
    page: Page,
}

enum Hop {
    Redirect(Url),
    Complete(Reply),
}

impl Reply {
    fn successful(self) -> Result<Page> {
        ensure!(
            self.status.is_success(),
            "HTTP {} at {}",
            self.status,
            self.page.url
        );
        Ok(self.page)
    }
}

pub async fn fetch_public(
    url: Url,
    config: &CrawlConfig,
    headers: &HeaderMap,
    allowed: impl Fn(&Url) -> bool,
) -> Result<Page> {
    fetch(url, config, headers, allowed).await?.successful()
}

async fn fetch(
    mut url: Url,
    config: &CrawlConfig,
    headers: &HeaderMap,
    allowed: impl Fn(&Url) -> bool,
) -> Result<Reply> {
    let origin = url.origin();
    let empty = HeaderMap::new();
    for _ in 0..=5 {
        ensure!(allowed(&url), "URL outside the permitted scope: {url}");
        let request_headers = if url.origin() == origin {
            headers
        } else {
            &empty
        };
        match fetch_hop(url, config, request_headers).await? {
            Hop::Complete(reply) => return Ok(reply),
            Hop::Redirect(next) => url = next,
        }
    }
    bail!("too many redirects")
}

async fn fetch_hop(url: Url, config: &CrawlConfig, headers: &HeaderMap) -> Result<Hop> {
    let attempt = async {
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none(),
            "invalid public URL"
        );
        let hostname = url.host().context("missing host")?.to_string();
        let lookup = hostname.trim_matches(['[', ']']);
        let port = url.port_or_known_default().context("missing port")?;
        let ips: Vec<_> = tokio::net::lookup_host((lookup, port)).await?.collect();
        ensure!(
            !ips.is_empty() && ips.iter().all(|address| validate_ip(address.ip())),
            "SSRF guard rejected {lookup}"
        );
        let client = reqwest::Client::builder()
            .tls_backend_native()
            .no_proxy()
            .user_agent(USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(lookup, &ips)
            .timeout(config.per_request_timeout)
            .build()?;
        let mut response = client
            .get(url.clone())
            .headers(headers.clone())
            .send()
            .await?;
        let status = response.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .context("redirect without Location")?
                .to_str()?;
            let mut target = url.join(location)?;
            target.set_fragment(None);
            ensure!(
                url.scheme() != "https" || target.scheme() == "https",
                "HTTPS downgrade"
            );
            return Ok(Hop::Redirect(target));
        }
        let mime_html = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                let mime = value.split(';').next().unwrap_or_default().trim();
                mime.eq_ignore_ascii_case("text/html")
                    || mime.eq_ignore_ascii_case("application/xhtml+xml")
            });
        let mut bytes = Vec::new();
        if status.is_success() {
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    chunk.len() <= config.max_body_bytes.saturating_sub(bytes.len()),
                    "response body exceeds {} bytes",
                    config.max_body_bytes
                );
                bytes.extend_from_slice(&chunk);
            }
        }
        let body = String::from_utf8(bytes)?;
        let start = body.trim_start_matches('\u{feff}').trim_start();
        let prefix = start
            .chars()
            .take(18)
            .collect::<String>()
            .to_ascii_lowercase();
        let html = mime_html
            || [
                "<!doctype html",
                "<html",
                "<head",
                "<body",
                "<div",
                "<main",
                "<article",
            ]
            .iter()
            .any(|tag| prefix.starts_with(tag));
        Ok(Hop::Complete(Reply {
            status,
            page: Page { url, body, html },
        }))
    };
    tokio::time::timeout(config.per_request_timeout, attempt).await?
}

type Robots = Arc<OnceCell<Option<String>>>;

#[derive(Default)]
pub struct RobotsCache(Mutex<HashMap<String, Robots>>);

impl RobotsCache {
    async fn permits(&self, url: &Url, config: &CrawlConfig) -> Result<()> {
        let origin = url.origin();
        let cell = self
            .0
            .lock()
            .await
            .entry(origin.ascii_serialization())
            .or_default()
            .clone();
        let rules = cell
            .get_or_init(|| async {
                let robots_url = url.join("/robots.txt").ok()?;
                match fetch(robots_url, config, &HeaderMap::new(), |candidate| {
                    candidate.origin() == origin && candidate.path() == "/robots.txt"
                })
                .await
                {
                    Ok(reply) if reply.status.is_success() => Some(reply.page.body),
                    Ok(reply) if matches!(reply.status.as_u16(), 404 | 410) => Some(String::new()),
                    _ => None,
                }
            })
            .await;
        let rules = rules.as_deref().context("robots.txt unavailable")?;
        ensure!(
            robotstxt::DefaultMatcher::default().one_agent_allowed_by_robots(
                rules,
                USER_AGENT,
                url.as_str()
            ),
            "robots.txt disallows {url}"
        );
        Ok(())
    }

    pub async fn fetch(
        &self,
        mut url: Url,
        config: &CrawlConfig,
        allowed: impl Fn(&Url) -> bool,
    ) -> Result<Page> {
        let headers = HeaderMap::new();
        for _ in 0..=5 {
            ensure!(allowed(&url), "URL outside the permitted scope: {url}");
            self.permits(&url, config).await?;
            match fetch_hop(url, config, &headers).await? {
                Hop::Complete(reply) => return reply.successful(),
                Hop::Redirect(next) => url = next,
            }
        }
        bail!("too many redirects")
    }
}

fn in_scope(url: &Url, hosts: &HashSet<String>) -> bool {
    url.host_str().is_some_and(|host| hosts.contains(host)) && is_technical(url)
}

fn related_links(page: &Page) -> Vec<Url> {
    if page.html {
        return Selector::parse("a[href]")
            .ok()
            .map_or_else(Vec::new, |selector| {
                Html::parse_document(&page.body)
                    .select(&selector)
                    .filter_map(|link| page.url.join(link.value().attr("href")?).ok())
                    .collect()
            });
    }
    page.body
        .split("](")
        .skip(1)
        .filter_map(|tail| {
            let link = tail.split(')').next()?.split_whitespace().next()?;
            page.url.join(link.trim_matches(['<', '>'])).ok()
        })
        .collect()
}

fn clean_html(body: &str) -> Result<Option<String>> {
    let converter = htmd::HtmlToMarkdown::builder()
        .skip_tags(vec![
            "nav", "footer", "header", "aside", "script", "style", "noscript", "svg",
        ])
        .build();
    let markdown = converter.convert(body)?;
    Ok((markdown.chars().filter(|c| !c.is_whitespace()).count() >= 200).then_some(markdown))
}

#[derive(Default)]
pub struct CrawlOutput {
    pub chunks: Vec<DocChunk>,
    pub urls: Vec<Url>,
    pub attempted: usize,
    pub github_orgs: BTreeSet<String>,
    pub mcp_endpoints: BTreeSet<Url>,
}

pub fn is_mcp_url(url: &Url) -> bool {
    matches!(
        url.path().trim_end_matches('/').rsplit('/').next(),
        Some("mcp" | "mcp.json" | "mcp-server.json")
    )
}

pub fn canonical_key(url: &Url) -> Url {
    let mut key = url.clone();
    let path = url.path().trim_end_matches('/');
    key.set_path(
        path.strip_suffix(".md")
            .unwrap_or(path)
            .trim_end_matches('/'),
    );
    key.set_fragment(None);
    key
}

fn preferred_urls<'a>(urls: impl IntoIterator<Item = &'a Url>) -> HashMap<Url, &'a Url> {
    let mut preferred = HashMap::new();
    for url in urls {
        let key = canonical_key(url);
        preferred
            .entry(key)
            .and_modify(|current: &mut &Url| {
                if current.path().ends_with(".md") && !url.path().ends_with(".md") {
                    *current = url;
                }
            })
            .or_insert(url);
    }
    preferred
}

pub fn canonicalize_chunks(chunks: Vec<DocChunk>) -> Vec<DocChunk> {
    let preferred: HashSet<_> = preferred_urls(chunks.iter().map(|chunk| &chunk.url))
        .into_values()
        .cloned()
        .collect();
    chunks
        .into_iter()
        .filter(|chunk| preferred.contains(&chunk.url))
        .map(|mut chunk| {
            chunk.heading = clean_heading(&chunk.heading);
            chunk
        })
        .collect()
}

fn clean_heading(heading: &str) -> String {
    let mut output = String::new();
    let mut remaining = heading;
    while let Some((prefix, anchor)) = remaining.split_once("](#") {
        let (Some((text, label)), Some((_, rest))) =
            (prefix.rsplit_once('['), anchor.split_once(')'))
        else {
            break;
        };
        output.push_str(text);
        output.push_str(label);
        remaining = rest;
    }
    output.push_str(remaining);
    output
        .replace("**", "")
        .replace("__", "")
        .replace('\x60', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_boilerplate(heading: &str) -> bool {
    [
        "Querying This Documentation",
        "Pages",
        "Table of Contents",
        "On this page",
    ]
    .iter()
    .any(|label| heading.eq_ignore_ascii_case(label))
}

pub async fn crawl_technical_docs(
    seeds: Vec<Url>,
    hosts: HashSet<String>,
    config: &CrawlConfig,
) -> Result<CrawlOutput> {
    ensure!(
        config.concurrency > 0 && config.max_pages > 0,
        "crawl limits must be positive"
    );
    let robots = RobotsCache::default();
    let mut visited = HashSet::new();
    let mut crawled = HashSet::new();
    let mut next = seeds;
    let mut output = CrawlOutput::default();
    for _ in 0..=config.max_depth {
        let remaining = config.max_pages.saturating_sub(visited.len());
        let frontier: Vec<_> = next
            .drain(..)
            .map(|mut url| {
                url.set_fragment(None);
                url
            })
            .filter(|url| in_scope(url, &hosts) && visited.insert(url.clone()))
            .take(remaining)
            .collect();
        if frontier.is_empty() {
            break;
        }
        let pages: Vec<_> = stream::iter(frontier)
            .map(|url| robots.fetch(url, config, |url| in_scope(url, &hosts)))
            .buffered(config.concurrency)
            .collect()
            .await;
        for page in pages.into_iter().flatten() {
            if !crawled.insert(page.url.clone()) {
                continue;
            }
            let markdown = if page.html {
                let Some(markdown) = clean_html(&page.body)? else {
                    continue;
                };
                markdown
            } else {
                if page.body.trim().is_empty() || page.body.contains('\0') {
                    continue;
                }
                page.body.clone()
            };
            for link in related_links(&page) {
                if link.scheme() == "https"
                    && link.host_str().is_some_and(|host| hosts.contains(host))
                    && is_mcp_url(&link)
                {
                    output.mcp_endpoints.insert(link.clone());
                }
                if link.host_str() == Some("github.com")
                    && let Some(org) = link.path_segments().and_then(|mut parts| parts.next())
                    && !org.is_empty()
                {
                    output.github_orgs.insert(org.to_owned());
                }
                if in_scope(&link, &hosts) && !visited.contains(&link) {
                    next.push(link);
                }
            }
            let title = if page.html {
                Selector::parse("title")
                    .ok()
                    .and_then(|selector| {
                        Html::parse_document(&page.body)
                            .select(&selector)
                            .next()
                            .map(|title| title.text().collect::<String>())
                    })
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| page.url.path().to_owned())
            } else {
                page.url.path().to_owned()
            };
            output
                .chunks
                .extend(chunk_markdown(&page.url, &title, &markdown));
            output.urls.push(page.url);
        }
    }
    let preferred: HashSet<_> = preferred_urls(&output.urls)
        .into_values()
        .cloned()
        .collect();
    output.urls.retain(|url| preferred.contains(url));
    output.chunks = canonicalize_chunks(output.chunks);
    output.attempted = visited.len();
    Ok(output)
}

fn emit(chunks: &mut Vec<DocChunk>, url: &Url, title: &str, heading: &str, content: &mut String) {
    let body = content.trim();
    if !body.is_empty() {
        chunks.push(DocChunk {
            chunk_id: sha256(format!("{url}\n{heading}\n{}\n{body}", chunks.len())),
            url: url.clone(),
            title: title.into(),
            heading: clean_heading(heading),
            content: body.into(),
            sha256: sha256(body),
            byte_len: body.len(),
            contains_code: body.lines().any(|line| fence(line).is_some()),
        });
    }
    content.clear();
}

fn fence(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let mark = trimmed.chars().next()?;
    let count = trimmed.chars().take_while(|ch| *ch == mark).count();
    (matches!(mark, '\x60' | '~') && count >= 3).then_some((mark, count))
}

pub fn chunk_markdown(url: &Url, title: &str, markdown: &str) -> Vec<DocChunk> {
    let (mut chunks, mut content, mut heading, mut open) = (vec![], String::new(), title, None);
    for line in markdown.lines() {
        let marker = fence(line);
        if open.is_none() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("# ")
                || trimmed.starts_with("## ")
                || trimmed.starts_with("### ")
            {
                emit(&mut chunks, url, title, heading, &mut content);
                heading = trimmed.trim_start_matches('#').trim();
            } else if content.len() >= 1800
                && (marker.is_some() || line.is_empty() || content.len() >= 2200)
            {
                emit(&mut chunks, url, title, heading, &mut content);
            }
            open = marker;
        } else if let (Some((open_char, open_len)), Some((mark, len))) = (open, marker)
            && mark == open_char
            && len >= open_len
            && line.trim().trim_matches(mark).is_empty()
        {
            open = None;
        }
        content.push_str(line);
        content.push('\n');
    }
    emit(&mut chunks, url, title, heading, &mut content);
    chunks
}

pub fn build_index(root: &Path, chunks: &[DocChunk]) -> Result<IndexStats> {
    let chunks = canonicalize_chunks(chunks.to_vec());
    let path = root.join(".poc-index");
    fs::create_dir_all(&path)?;
    let mut builder = Schema::builder();
    let id = builder.add_text_field("chunk", STORED);
    let title = builder.add_text_field("title", TEXT);
    let heading = builder.add_text_field("heading", TEXT);
    let body = builder.add_text_field("content", TEXT);
    let schema = builder.build();
    let index = Index::open_or_create(tantivy::directory::MmapDirectory::open(&path)?, schema)?;
    let mut writer = index.writer(32_000_000)?;
    writer.delete_all_documents()?;
    let mut manifest_file = tempfile::NamedTempFile::new_in(&path)?;
    let mut manifest = BufWriter::new(manifest_file.as_file_mut());
    for chunk in &chunks {
        let encoded = serde_json::to_string(chunk)?;
        writer.add_document(
            tantivy::doc!(id => encoded.as_str(), title => chunk.title.as_str(),
            heading => chunk.heading.as_str(), body => chunk.content.as_str()),
        )?;
        manifest.write_all(encoded.as_bytes())?;
        writeln!(manifest)?;
    }
    manifest.flush()?;
    drop(manifest);
    writer.commit()?;
    manifest_file.persist(path.join("chunks.jsonl"))?;
    Ok(IndexStats {
        indexed_chunks: chunks.len(),
        indexed_pages: chunks
            .iter()
            .map(|chunk| &chunk.url)
            .collect::<HashSet<_>>()
            .len(),
    })
}

pub fn query_index(root: &Path, query: &str, top_k: usize) -> Result<Vec<ScoredChunk>> {
    if top_k == 0 {
        return Ok(Vec::new());
    }
    let path = if root.file_name().is_some_and(|name| name == ".poc-index") {
        root.to_path_buf()
    } else {
        root.join(".poc-index")
    };
    let index = Index::open_in_dir(&path)?;
    let schema = index.schema();
    let id = schema.get_field("chunk")?;
    let parser = QueryParser::for_index(
        &index,
        vec![
            schema.get_field("title")?,
            schema.get_field("heading")?,
            schema.get_field("content")?,
        ],
    );
    let terms = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|term| !term.is_empty())
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(" ");
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let query_ast = parser.parse_query(&terms)?;
    let searcher = index.reader()?.searcher();
    #[cfg(feature = "neural")]
    let limit = top_k.max(25).saturating_mul(4);
    #[cfg(not(feature = "neural"))]
    let limit = top_k.saturating_mul(4);
    let hits = searcher.search(&query_ast, &TopDocs::with_limit(limit).order_by_score())?;
    let results = hits
        .into_iter()
        .map(|(score, address)| {
            let doc = searcher.doc::<TantivyDocument>(address)?;
            let raw = doc
                .get_first(id)
                .and_then(|value| value.as_str())
                .context("missing chunk payload")?;
            let mut chunk: DocChunk = serde_json::from_str(raw)?;
            ensure!(
                chunk.sha256 == sha256(&chunk.content) && chunk.byte_len == chunk.content.len(),
                "indexed chunk digest or length mismatch"
            );
            chunk.heading = clean_heading(&chunk.heading);
            Ok(ScoredChunk { chunk, score })
        })
        .collect::<Result<Vec<_>>>()?;
    let preferred = preferred_urls(results.iter().map(|hit| &hit.chunk.url))
        .into_values()
        .cloned()
        .collect::<HashSet<_>>();
    let results: Vec<_> = results
        .into_iter()
        .filter(|hit| !is_boilerplate(&hit.chunk.heading) && preferred.contains(&hit.chunk.url))
        .collect();
    #[cfg(feature = "neural")]
    let results = neural_rerank(query, results.into_iter().take(25).collect())?;
    Ok(results.into_iter().take(top_k).collect())
}

#[cfg(feature = "neural")]
fn neural_rerank(query: &str, mut hits: Vec<ScoredChunk>) -> Result<Vec<ScoredChunk>> {
    use fastembed::{TextEmbedding, TextInitOptions};
    if hits.is_empty() {
        return Ok(hits);
    }
    let mut model =
        TextEmbedding::try_new(TextInitOptions::default().with_show_download_progress(false))?;
    let input: Vec<_> = std::iter::once(query)
        .chain(hits.iter().map(|hit| hit.chunk.content.as_str()))
        .collect();
    let vectors = model.embed(input, None)?;
    let mut cosine: Vec<_> = vectors[1..]
        .iter()
        .enumerate()
        .map(|(index, vector)| {
            let dot = vectors[0]
                .iter()
                .zip(vector)
                .map(|(a, b)| a * b)
                .sum::<f32>();
            let norm =
                |values: &[f32]| values.iter().map(|value| value * value).sum::<f32>().sqrt();
            (index, dot / (norm(&vectors[0]) * norm(vector)))
        })
        .collect();
    cosine.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (rank, (index, _)) in cosine.into_iter().enumerate() {
        hits[index].score = 1.0 / (61 + index) as f32 + 1.0 / (61 + rank) as f32;
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_markdown_heading_anchors() {
        assert_eq!(
            clean_heading("**Key Takeaways**[](#key-takeaways)"),
            "Key Takeaways"
        );
        assert_eq!(clean_heading("__[On this page](#home)__"), "On this page");
    }

    #[test]
    fn aliases_prefer_a_crawled_canonical_url_and_filter_navigation() -> Result<()> {
        let html = Url::parse("https://test.invalid/docs/guide")?;
        let markdown = Url::parse("https://test.invalid/docs/guide.md")?;
        let standalone = Url::parse("https://test.invalid/docs/other.md")?;
        let mut chunks = chunk_markdown(&markdown, "Guide", "## Key Takeaways\nSDK authentication");
        chunks.extend(chunk_markdown(
            &html,
            "Guide",
            "## Key Takeaways\nSDK authentication\n## Pages\nSDK authentication",
        ));
        chunks.extend(chunk_markdown(
            &standalone,
            "Other",
            "## Endpoints\nSDK authentication",
        ));
        let directory = tempfile::tempdir()?;
        let stats = build_index(directory.path(), &chunks)?;
        assert_eq!(stats.indexed_pages, 2);
        #[cfg(not(feature = "neural"))]
        {
            let hits = query_index(directory.path(), "SDK authentication", 8)?;
            assert!(hits.iter().any(|hit| hit.chunk.url == html));
            assert!(hits.iter().any(|hit| hit.chunk.url == standalone));
            assert!(
                hits.iter()
                    .all(|hit| hit.chunk.url != markdown && hit.chunk.heading != "Pages")
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn local_http_is_blocked_before_connecting() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = Url::parse(&format!("http://{}/docs", listener.local_addr()?))?;
        let error = fetch_public(
            url,
            &CrawlConfig::default(),
            &HeaderMap::new(),
            is_technical,
        )
        .await
        .err()
        .context("guard allowed loopback")?;
        assert!(error.to_string().contains("SSRF"));
        assert!(validate_ip("64:ff9b::808:808".parse()?));
        assert!(validate_ip("2001:4860:4860::8888".parse()?));
        for ip in [
            "10.0.0.1",
            "172.16.0.1",
            "192.168.0.1",
            "169.254.0.1",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
        ] {
            assert!(!validate_ip(ip.parse()?));
        }
        Ok(())
    }

    #[test]
    fn scope_and_spa() -> Result<()> {
        assert!(is_technical(&Url::parse(
            "https://test.invalid/reference/auth"
        )?));
        assert!(!is_technical(&Url::parse(
            "https://test.invalid/docs/blog/story"
        )?));
        assert!(!is_technical(&Url::parse("https://test.invalid/docsify")?));
        let shell = format!(
            "<nav>{}</nav><div id='root'></div><script>app()</script>",
            "menu".repeat(100)
        );
        assert!(clean_html(&shell)?.is_none());
        assert!(clean_html(&format!("<article>{}</article>", "docs ".repeat(55)))?.is_some());
        Ok(())
    }

    #[test]
    fn preserves_code_and_ranks_bm25() -> Result<()> {
        let url = Url::parse("https://test.invalid/docs")?;
        let ticks = "\x60\x60\x60";
        let code = format!(
            "# curl\n{ticks}python\n## code\n{}\n{ticks}\n## Tokens\nbearer authentication",
            "a\n".repeat(2000)
        );
        let mut chunks = chunk_markdown(&url, "Reference", &code);
        assert_eq!(chunks.len(), 2);
        assert!(chunks[0].content.contains("## code"));
        assert!(chunks[0].content.ends_with(ticks));
        chunks.extend(chunk_markdown(
            &url,
            "Schema",
            "## Pagination\npagination cursors",
        ));
        let directory = tempfile::tempdir()?;
        build_index(directory.path(), &chunks)?;
        #[cfg(not(feature = "neural"))]
        assert_eq!(
            query_index(directory.path(), "bearer authentication", 5)?[0]
                .chunk
                .heading,
            "Tokens"
        );
        Ok(())
    }
}
