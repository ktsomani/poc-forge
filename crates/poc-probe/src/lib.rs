use anyhow::{Context, Result, ensure};
use futures::{StreamExt, stream};
use poc_core::{CrawlConfig, EndpointSummary, ProspectSurface, RepoSignal};
use poc_index::{RobotsCache, build_index, crawl_technical_docs, fetch_public, is_technical};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::Write,
    path::Path,
};
use url::Url;

pub struct ProbeOptions<'a> {
    pub domain: &'a str,
    pub github: Option<&'a str>,
    pub cache: &'a Path,
    pub fresh: bool,
    pub crawl: CrawlConfig,
}

pub fn normalize_domain(domain: &str) -> Result<String> {
    let url = Url::parse(&format!("https://{domain}/"))?;
    let url::Host::Domain(host) = url.host().context("missing domain")? else {
        anyhow::bail!("provide a public DNS domain");
    };
    ensure!(
        host.contains('.') && domain.eq_ignore_ascii_case(host),
        "provide a bare DNS domain"
    );
    Ok(host.to_owned())
}

fn valid_org(org: &str) -> bool {
    !org.is_empty()
        && org.len() <= 39
        && org.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn cache_read(
    root: &Path,
    domain: &str,
    github: Option<&str>,
    max_pages: usize,
) -> Option<ProspectSurface> {
    let key = fs::read_to_string(root.join("source-key")).ok()?;
    if key != cache_key(domain, github, max_pages)
        || !root.join(".poc-index/meta.json").is_file()
        || !root.join(".poc-index/chunks.jsonl").is_file()
    {
        return None;
    }
    let mut surface: ProspectSurface =
        serde_json::from_slice(&fs::read(root.join("surface.json")).ok()?).ok()?;
    surface.assess().ok()?;
    (surface.domain == domain).then_some(surface)
}

fn cache_key(domain: &str, github: Option<&str>, max_pages: usize) -> String {
    format!(
        "2\n{domain}\n{}\n{max_pages}",
        github.unwrap_or_default().to_ascii_lowercase()
    )
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub async fn probe(options: &ProbeOptions<'_>) -> Result<ProspectSurface> {
    let domain = normalize_domain(options.domain)?;
    ensure!(
        options.github.is_none_or(valid_org),
        "invalid GitHub organization"
    );
    ensure!(
        options.crawl.concurrency > 0 && options.crawl.max_pages > 0,
        "crawl limits must be positive"
    );
    fs::create_dir_all(options.cache)?;
    let lock_path = options.cache.join(".probe.lock");
    let _lock = tokio::task::spawn_blocking(move || -> Result<fs::File> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        file.lock()?;
        Ok(file)
    })
    .await??;
    if !options.fresh
        && let Some(surface) = cache_read(
            options.cache,
            &domain,
            options.github,
            options.crawl.max_pages,
        )
    {
        return Ok(surface);
    }

    let docs = format!("docs.{domain}");
    let api = format!("api.{domain}");
    let hosts = HashSet::from([domain.clone(), docs.clone(), api.clone()]);
    let discovery_paths = [
        (&domain, "/llms.txt"),
        (&domain, "/llms-full.txt"),
        (&docs, "/llms.txt"),
        (&domain, "/openapi.json"),
        (&domain, "/openapi.yaml"),
        (&domain, "/swagger.json"),
        (&docs, "/openapi.json"),
        (&api, "/openapi.json"),
        (&domain, "/.well-known/mcp.json"),
        (&api, "/mcp"),
        (&domain, "/sitemap.xml"),
    ];
    let candidates = discovery_paths
        .iter()
        .map(|(host, path)| Url::parse(&format!("https://{host}{path}")))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let robots = RobotsCache::default();
    let crawl = &options.crawl;
    let pages = stream::iter(candidates)
        .map(|url| {
            let requested_sitemap = url.path() == "/sitemap.xml";
            let hosts = &hosts;
            let robots = &robots;
            async move {
                robots
                    .fetch(url, crawl, |candidate| {
                        candidate.scheme() == "https"
                            && candidate
                                .host_str()
                                .is_some_and(|host| hosts.contains(host))
                            && if requested_sitemap {
                                candidate.path() == "/sitemap.xml"
                            } else {
                                is_technical(candidate)
                            }
                    })
                    .await
            }
        })
        .buffered(crawl.concurrency)
        .collect::<Vec<_>>()
        .await;

    let mut surface = ProspectSurface {
        domain,
        ..Default::default()
    };
    let mut seeds = Vec::new();
    let mut discovery_errors = Vec::new();
    for page in pages {
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                if discovery_errors.len() < 3 {
                    discovery_errors.push(format!("{error:#}"));
                }
                continue;
            }
        };
        if page.url.path() == "/sitemap.xml" {
            seeds.extend(sitemap_urls(&page.body, &hosts));
            continue;
        }
        if page.url.path().contains("openapi.") || page.url.path().contains("swagger.") {
            let endpoints = openapi_endpoints(&page.url, &page.body);
            if endpoints.is_empty() {
                continue;
            }
            surface.openapi_endpoints.extend(endpoints);
            surface.auth_mechanisms.extend(openapi_auth(&page.body));
        }
        if poc_index::is_mcp_url(&page.url) && serde_json::from_str::<Value>(&page.body).is_ok() {
            surface.mcp_endpoints.push(page.url.clone());
        }
        seeds.push(page.url);
    }
    for path in ["/docs", "/api", "/reference", "/sdk", "/developers"] {
        seeds.push(Url::parse(&format!("https://{}{path}", surface.domain))?);
        seeds.push(Url::parse(&format!("https://{docs}{path}"))?);
    }
    surface
        .openapi_endpoints
        .sort_by(|a, b| (&a.path, &a.method, &a.spec_url).cmp(&(&b.path, &b.method, &b.spec_url)));
    surface
        .openapi_endpoints
        .dedup_by(|a, b| a.path == b.path && a.method == b.method);
    let mut output = crawl_technical_docs(seeds, hosts, crawl).await?;
    if let Some(org) = options.github.or_else(|| {
        output
            .github_orgs
            .iter()
            .find(|org| valid_org(org))
            .map(String::as_str)
    }) {
        let (repos, raw) = github_repos(org, crawl).await?;
        surface.github_repos = repos;
        let raw_hosts = HashSet::from(["raw.githubusercontent.com".to_owned()]);
        if !raw.is_empty() && output.attempted < crawl.max_pages {
            let github_crawl = CrawlConfig {
                max_pages: crawl.max_pages - output.attempted,
                max_depth: 0,
                ..crawl.clone()
            };
            let github_docs = crawl_technical_docs(raw, raw_hosts, &github_crawl).await?;
            output.urls.extend(github_docs.urls);
            output.chunks.extend(github_docs.chunks);
        }
    }
    surface.technical_urls = output.urls;
    surface.mcp_endpoints.extend(output.mcp_endpoints);
    surface.mcp_endpoints.sort();
    surface.mcp_endpoints.dedup();
    surface.auth_mechanisms.sort();
    surface.auth_mechanisms.dedup();
    surface.indexed_chunks = output.chunks.len();
    surface.assess().map_err(|error| match error {
        poc_core::ForgeError::InsufficientSurface(detail) if !discovery_errors.is_empty() => {
            poc_core::ForgeError::InsufficientSurface(format!(
                "{detail} Discovery examples: {}",
                discovery_errors.join(" | ")
            ))
        }
        error => error,
    })?;
    // Remove the cache key before publishing so an interrupted refresh is treated as a miss.
    let key_path = options.cache.join("source-key");
    match fs::remove_file(&key_path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    build_index(options.cache, &output.chunks)?;
    atomic_write(
        &options.cache.join("surface.json"),
        &serde_json::to_vec_pretty(&surface)?,
    )?;
    atomic_write(
        &key_path,
        cache_key(&surface.domain, options.github, crawl.max_pages).as_bytes(),
    )?;
    Ok(surface)
}

#[derive(serde::Deserialize)]
struct Sitemap {
    #[serde(rename = "url", default)]
    urls: Vec<SitemapEntry>,
}
#[derive(serde::Deserialize)]
struct SitemapEntry {
    loc: Url,
}

fn sitemap_urls(body: &str, hosts: &HashSet<String>) -> Vec<Url> {
    quick_xml::de::from_str::<Sitemap>(body).map_or_else(
        |_| Vec::new(),
        |map| {
            map.urls
                .into_iter()
                .map(|entry| entry.loc)
                .filter(|url| {
                    url.scheme() == "https"
                        && url.host_str().is_some_and(|host| hosts.contains(host))
                        && is_technical(url)
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .take(50)
                .collect()
        },
    )
}

fn openapi_endpoints(url: &Url, body: &str) -> Vec<EndpointSummary> {
    let Ok(spec) = serde_yaml::from_str::<Value>(body) else {
        return vec![];
    };
    if spec.get("openapi").and_then(Value::as_str).is_none()
        && spec.get("swagger").and_then(Value::as_str).is_none()
    {
        return vec![];
    }
    let Some(paths) = spec["paths"].as_object() else {
        return vec![];
    };
    let mut endpoints = Vec::new();
    for (path, operations) in paths.iter().filter(|(path, _)| path.starts_with('/')) {
        for method in [
            "get", "put", "post", "delete", "options", "head", "patch", "trace",
        ] {
            if let Some(operation) = operations.get(method).filter(|value| value.is_object()) {
                endpoints.push(EndpointSummary {
                    spec_url: url.clone(),
                    path: path.clone(),
                    method: method.to_uppercase(),
                    summary: operation["summary"].as_str().unwrap_or_default().to_owned(),
                });
            }
        }
    }
    endpoints
}

fn openapi_auth(body: &str) -> Vec<String> {
    let Ok(spec) = serde_yaml::from_str::<Value>(body) else {
        return Vec::new();
    };
    spec.pointer("/components/securitySchemes")
        .or_else(|| spec.get("securityDefinitions"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, config)| {
            let kind = config.get("type")?.as_str()?;
            let detail = config
                .get("scheme")
                .or_else(|| config.get("name"))
                .and_then(Value::as_str);
            Some(detail.map_or_else(
                || format!("{name} ({kind})"),
                |detail| format!("{name} ({kind}, {detail})"),
            ))
        })
        .collect()
}

async fn github_repos(org: &str, crawl: &CrawlConfig) -> Result<(Vec<RepoSignal>, Vec<Url>)> {
    let url = Url::parse(&format!(
        "https://api.github.com/search/repositories?q=org:{org}+is:public+fork:false&sort=stars&order=desc&per_page=5"
    ))?;
    let mut headers = reqwest::header::HeaderMap::new();
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        headers.insert("authorization", format!("Bearer {token}").parse()?);
    }
    let Ok(page) = fetch_public(url, crawl, &headers, |candidate| {
        candidate.scheme() == "https"
            && candidate.host_str() == Some("api.github.com")
            && candidate.path() == "/search/repositories"
    })
    .await
    else {
        return Ok((vec![], vec![]));
    };
    let data: Value = serde_json::from_str(&page.body)?;
    let repos = data["items"]
        .as_array()
        .context("invalid GitHub repository response")?;
    let results = stream::iter(repos.iter().take(5))
        .map(|repo| github_manifest(org, repo, crawl))
        .buffered(crawl.concurrency)
        .collect::<Vec<_>>()
        .await;
    let mut signals = Vec::new();
    let mut raw = Vec::new();
    for result in results {
        if let Some((signal, readme)) = result? {
            raw.push(signal.manifest_url.clone());
            raw.push(readme);
            signals.push(signal);
        }
    }
    Ok((signals, raw))
}

async fn github_manifest(
    org: &str,
    repo: &Value,
    crawl: &CrawlConfig,
) -> Result<Option<(RepoSignal, Url)>> {
    let Some(name) = repo["name"].as_str() else {
        return Ok(None);
    };
    let Some(branch) = repo["default_branch"].as_str() else {
        return Ok(None);
    };
    if repo["fork"].as_bool() != Some(false)
        || repo["private"].as_bool() != Some(false)
        || !repo["owner"]["login"]
            .as_str()
            .is_some_and(|owner| owner.eq_ignore_ascii_case(org))
    {
        return Ok(None);
    }
    let repo_url = Url::parse(&format!("https://github.com/{org}/{name}"))?;
    let root = Url::parse(&format!(
        "https://raw.githubusercontent.com/{org}/{name}/refs/heads/{branch}/"
    ))?;
    for file in ["pyproject.toml", "package.json", "Cargo.toml"] {
        let url = root.join(file)?;
        let Ok(page) = fetch_public(url, crawl, &Default::default(), |candidate| {
            candidate.scheme() == "https"
                && candidate.host_str() == root.host_str()
                && candidate.path().starts_with(root.path())
                && is_technical(candidate)
        })
        .await
        else {
            continue;
        };
        let manifest: Option<Value> = if file.ends_with(".json") {
            serde_json::from_str(&page.body).ok()
        } else {
            toml::from_str::<toml::Value>(&page.body)
                .ok()
                .and_then(|value| serde_json::to_value(value).ok())
        };
        if let Some(manifest) = manifest.filter(Value::is_object) {
            return Ok(Some((
                RepoSignal {
                    name: name.to_owned(),
                    url: repo_url,
                    stars: repo["stargazers_count"].as_u64().unwrap_or_default(),
                    manifest_url: page.url,
                    manifest,
                },
                root.join("README.md")?,
            )));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hit_miss_and_surface_gate() -> Result<()> {
        let cache = tempfile::tempdir()?;
        let root = cache.path();
        let domain = "test.invalid";
        assert!(cache_read(root, domain, None, 30).is_none());
        let mut surface = ProspectSurface {
            domain: domain.into(),
            indexed_chunks: 2,
            ..Default::default()
        };
        let error = surface
            .assess()
            .err()
            .context("accepted insufficient surface")?;
        assert!(matches!(
            error,
            poc_core::ForgeError::InsufficientSurface(_)
        ));
        assert_eq!(error.exit_code(), 2);
        surface.indexed_chunks = 3;
        surface.assess()?;
        build_index(root, &[])?;
        atomic_write(&root.join("surface.json"), &serde_json::to_vec(&surface)?)?;
        atomic_write(
            &root.join("source-key"),
            cache_key(domain, None, 30).as_bytes(),
        )?;
        assert!(cache_read(root, domain, None, 30).is_some());
        assert!(cache_read(root, domain, Some("another"), 30).is_none());
        assert!(cache_read(root, domain, None, 31).is_none());
        Ok(())
    }

    #[test]
    fn parses_specs_and_filters_sitemap() -> Result<()> {
        let url = Url::parse("https://test.invalid/openapi.yaml")?;
        let spec = "openapi: 3.0.0\npaths:\n  /items:\n    get:\n      summary: List items\n    parameters: []";
        assert_eq!(openapi_endpoints(&url, spec)[0].method, "GET");
        let sitemap = r#"<urlset><url><loc>https://test.invalid/blog</loc></url><url><loc>https://test.invalid/docs</loc></url></urlset>"#;
        assert_eq!(
            sitemap_urls(sitemap, &HashSet::from(["test.invalid".into()])).len(),
            1
        );
        Ok(())
    }
}
