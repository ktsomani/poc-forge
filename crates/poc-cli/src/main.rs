use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use poc_core::{
    BenchReceipt, CrawlConfig, ForgeError, ProspectSurface, ScoredChunk, VendorBlueprint, sha256,
};
use poc_probe::ProbeOptions;
use poc_synth::SynthClient;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

mod openrouter;

#[derive(Parser)]
#[command(
    name = "poc-forge",
    version,
    about = "Build and benchmark a grounded Python proof of concept"
)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}
#[derive(Args)]
struct ProbeFlags {
    #[arg(long)]
    github: Option<String>,
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u16).range(1..=1000))]
    max_pages: u16,
    #[arg(long)]
    cache_dir: Option<PathBuf>,
    #[arg(long)]
    fresh: bool,
}
#[derive(Args)]
struct BlueprintFlag {
    #[arg(short = 'b', long, alias = "vendor", value_name = "NAME_OR_PATH")]
    blueprint: Option<String>,
}
#[derive(Subcommand)]
enum Action {
    /// Generate and benchmark a Python project.
    #[command(alias = "forge")]
    Run(RunArgs),
    /// Rerun static checks and the live benchmark.
    Verify {
        #[arg(value_name = "DIR", conflicts_with = "legacy_dir")]
        dir: Option<PathBuf>,
        #[arg(long = "dir", hide = true)]
        legacy_dir: Option<PathBuf>,
        #[command(flatten)]
        source: BlueprintFlag,
        #[arg(short = 'n', long, default_value_t = 5, value_parser = clap::value_parser!(u16).range(1..=1000))]
        trials: u16,
    },
    /// Discover and index a prospect's technical documentation.
    Probe {
        domain: String,
        #[command(flatten)]
        flags: ProbeFlags,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Search a prospect's cached index or a supplied directory.
    Search {
        #[arg(value_name = "DOMAIN_OR_DIR", conflicts_with = "legacy_index")]
        index: Option<String>,
        #[arg(value_name = "QUERY", conflicts_with = "legacy_query")]
        query: Option<String>,
        #[arg(long = "index", hide = true)]
        legacy_index: Option<String>,
        #[arg(long = "query", hide = true)]
        legacy_query: Option<String>,
        #[arg(short = 'k', long, default_value_t = 5, value_parser = clap::value_parser!(u16).range(1..=1000))]
        top_k: u16,
        #[arg(long)]
        json: bool,
    },
    /// Check the local toolchain and the selected blueprint credentials.
    Doctor {
        #[arg(value_name = "BLUEPRINT")]
        selection: Option<String>,
        #[command(flatten)]
        source: BlueprintFlag,
        #[arg(long)]
        openrouter: bool,
    },
}
#[derive(Args)]
struct RunArgs {
    #[arg(value_name = "DOMAIN", conflicts_with = "prospect")]
    domain: Option<String>,
    #[arg(long, hide = true)]
    prospect: Option<String>,
    #[command(flatten)]
    source: BlueprintFlag,
    #[command(flatten)]
    flags: ProbeFlags,
    #[arg(short = 'n', long, default_value_t = 8, value_parser = clap::value_parser!(u16).range(1..=1000))]
    trials: u16,
    #[arg(short, long)]
    out: Option<PathBuf>,
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    open: bool,
    /// Use OpenRouter and prompt to save a key on Windows when needed.
    #[arg(long)]
    openrouter: bool,
    /// Prompt for a new OpenRouter key and replace the saved key after validation.
    #[arg(long, requires = "openrouter")]
    replace_openrouter_key: bool,
}

fn configuration(error: anyhow::Error) -> anyhow::Error {
    ForgeError::Configuration(format!("{error:#}")).into()
}

struct Blueprint {
    config: VendorBlueprint,
    bytes: Vec<u8>,
}
impl Blueprint {
    fn load(name: &str) -> Result<Self> {
        let builtin: Option<(&str, &[u8])> = match name {
            "showdown" => Some((
                "blueprints/inference_showdown.toml",
                include_bytes!("../../../blueprints/inference_showdown.toml"),
            )),
            "gateway" => Some((
                "blueprints/llm_gateway.toml",
                include_bytes!("../../../blueprints/llm_gateway.toml"),
            )),
            "github" => Some((
                "blueprints/github_public.toml",
                include_bytes!("../../../blueprints/github_public.toml"),
            )),
            _ => None,
        };
        let bytes = if let Some((path, embedded)) = builtin {
            match fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => embedded.to_vec(),
                Err(error) => {
                    return Err(error).with_context(|| format!("reading blueprint {path}"));
                }
            }
        } else {
            fs::read(name).with_context(|| format!("reading blueprint {name}"))?
        };
        let config = toml::from_str(std::str::from_utf8(&bytes)?)?;
        poc_verify::validate_blueprint(&config)?;
        Ok(Self { config, bytes })
    }
}

fn slug(domain: &str) -> String {
    domain.replace('.', "-")
}

fn default_cache(domain: &str) -> PathBuf {
    Path::new(".poc-forge").join("cache").join(slug(domain))
}

async fn discover(domain: &str, flags: ProbeFlags) -> Result<(ProspectSurface, PathBuf)> {
    let cache = flags.cache_dir.unwrap_or_else(|| default_cache(domain));
    let surface = poc_probe::probe(&ProbeOptions {
        domain,
        github: flags.github.as_deref(),
        cache: &cache,
        fresh: flags.fresh,
        crawl: CrawlConfig {
            max_pages: usize::from(flags.max_pages),
            ..Default::default()
        },
    })
    .await?;
    Ok((surface, cache))
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(parent(path))?;
    let mut file = tempfile::NamedTempFile::new_in(parent(path))?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}
fn print_hits(results: &[ScoredChunk]) {
    for hit in results {
        let excerpt = hit.chunk.content.chars().take(240).collect::<String>();
        println!(
            "{:.4}  {}  {}\n  SHA-256 {}\n  {}",
            hit.score,
            hit.chunk.heading,
            hit.chunk.url,
            hit.chunk.sha256,
            excerpt.replace('\n', "\n  ")
        );
    }
}
fn print_surface(surface: &ProspectSurface) {
    println!(
        "{}  score {}/100  {} pages crawled  {} chunks indexed",
        surface.domain,
        surface.surface_score,
        surface.technical_urls.len(),
        surface.indexed_chunks
    );
    println!("OpenAPI operations: {}", surface.openapi_endpoints.len());
    let specs: std::collections::BTreeSet<_> = surface
        .openapi_endpoints
        .iter()
        .map(|entry| &entry.spec_url)
        .collect();
    for url in specs {
        println!("  OpenAPI {url}");
    }
    for url in surface.technical_urls.iter().filter(|url| {
        matches!(
            url.path().rsplit('/').next(),
            Some("llms.txt" | "llms-full.txt")
        )
    }) {
        println!("  llms.txt {url}");
    }
    for url in &surface.mcp_endpoints {
        println!("  MCP {url}");
    }
}
fn value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}
fn auto_synth() -> Result<SynthClient> {
    if ["POC_SYNTH_PROVIDER", "POC_SYNTH_BASE_URL"]
        .iter()
        .any(|name| value(name).is_some())
    {
        return SynthClient::from_env();
    }
    if let Some(key) = value("POC_SYNTH_API_KEY") {
        let provider = if key.starts_with("sk-or-v1-") {
            "openrouter"
        } else if key.starts_with("gsk_") {
            "groq"
        } else if key.starts_with("AIza") {
            "gemini"
        } else if key.starts_with("sk-ant-") {
            "anthropic"
        } else {
            "openai"
        };
        return SynthClient::from_detected(provider, key);
    }
    let openrouter = openrouter::configured_key();
    if let Ok(Some(key)) = &openrouter {
        return SynthClient::for_openrouter(key.clone());
    }
    openrouter?;
    for (provider, key) in [
        ("groq", "GROQ_API_KEY"),
        ("gemini", "GEMINI_API_KEY"),
        ("openai", "OPENAI_API_KEY"),
        ("anthropic", "ANTHROPIC_API_KEY"),
    ] {
        if let Some(key) = value(key) {
            return SynthClient::from_detected(provider, key);
        }
    }
    bail!(
        "set a synthesis key such as OPENROUTER_API_KEY, or use run --openrouter to save one on Windows"
    )
}
async fn command_version(program: &str, args: &[&str]) -> Result<String> {
    let output = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::process::Command::new(program)
            .args(args)
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    ensure!(
        output.status.success(),
        "{program} exited {}",
        output.status
    );
    Ok(String::from_utf8(output.stdout)?.trim().into())
}
async fn python_version() -> Result<String> {
    let args = [
        "-c",
        "import sys; print(sys.version.split()[0]); sys.exit(sys.version_info < (3, 11))",
    ];
    match command_version("python", &args).await {
        Ok(version) => Ok(version),
        Err(_) => command_version("python3", &args).await,
    }
}
fn check(label: &str, result: Result<String>, hint: &str) -> bool {
    match result {
        Ok(detail) => {
            println!("PASS     {label}  {detail}");
            true
        }
        Err(_) => {
            println!("MISSING  {label}  {hint}");
            false
        }
    }
}
async fn doctor(selection: &str, check_openrouter: bool) -> Result<()> {
    let blueprint = Blueprint::load(selection).map_err(configuration)?;
    let (rust, uv, python) = tokio::join!(
        command_version("rustc", &["--version"]),
        command_version("uv", &["--version"]),
        python_version()
    );
    let synthesis = if check_openrouter {
        openrouter::readiness()
    } else {
        auto_synth().map(|client| client.provider_name().to_owned())
    };
    let mut ready = check(
        "Rust",
        rust,
        "Install Rust stable with rustup and reopen your terminal.",
    );
    ready &= check("uv", uv, "Install uv and add it to PATH.");
    ready &= check(
        "Python >=3.11",
        python,
        "Install Python 3.11+ and add python to PATH.",
    );
    ready &= check(
        "Synthesis",
        synthesis,
        "Set POC_SYNTH_API_KEY or OPENROUTER_API_KEY, or use run --openrouter on Windows.",
    );
    for name in blueprint.config.required_vars() {
        let available = value(name).is_some()
            || (name == "OPENROUTER_API_KEY"
                && openrouter::configured_key().is_ok_and(|key| key.is_some()));
        if available {
            println!("PASS     {name}  configured");
        } else {
            ready = false;
            let hint = if cfg!(windows) {
                format!("$env:{name} = Read-Host '{name}' -MaskInput")
            } else {
                format!("read -rs {name} && export {name}")
            };
            println!("MISSING  {name}  {hint}");
        }
    }
    if ready && let Err(error) = openrouter::verification_env(&blueprint.config) {
        println!("MISSING  Blueprint runtime configuration  {error:#}");
        ready = false;
    }
    ensure!(
        ready,
        ForgeError::Configuration("doctor found missing prerequisites".into())
    );
    Ok(())
}

async fn forge(args: RunArgs) -> Result<()> {
    let domain = args
        .domain
        .or(args.prospect)
        .context("supply a prospect domain")
        .map_err(configuration)?;
    let domain = poc_probe::normalize_domain(&domain).map_err(configuration)?;
    let blueprint = Blueprint::load(args.source.blueprint.as_deref().unwrap_or("showdown"))
        .map_err(configuration)?;
    let out = args
        .out
        .unwrap_or_else(|| PathBuf::from(format!("poc-{}", slug(&domain))));
    let n = usize::from(args.trials);
    let (surface, cache) = discover(&domain, args.flags).await?;
    let grounded = poc_synth::ground(&cache, &blueprint.config)?;
    if args.dry_run {
        print_surface(&surface);
        print_hits(&grounded);
        match blueprint.config.estimated_cost(n) {
            Some(cost) => println!(
                "Estimated benchmark cost for {} requests: USD {cost:.4}",
                n * blueprint.config.tracks().len()
            ),
            None => println!(
                "Estimated benchmark cost requires per-request pricing or measured token usage."
            ),
        }
        return Ok(());
    }
    ensure!(
        !grounded.is_empty(),
        ForgeError::InsufficientSurface(
            "no relevant indexed technical chunks for synthesis".into()
        )
    );
    ensure!(
        !out.try_exists()?,
        "output already exists: {}",
        out.display()
    );
    fs::create_dir_all(parent(&out))?;
    let client = if args.openrouter {
        Some(
            openrouter::client(args.replace_openrouter_key)
                .await
                .map_err(configuration)?,
        )
    } else if blueprint.config.vendor.is_none() {
        Some(auto_synth().map_err(configuration)?)
    } else {
        None
    };
    let env = match &client {
        Some(client) if args.openrouter => client.runtime_env(&blueprint.config),
        _ => openrouter::verification_env(&blueprint.config),
    }
    .map_err(configuration)?;
    let surface_hash = sha256(serde_json::to_vec_pretty(&surface)?);
    let output = if blueprint.config.vendor.is_some() {
        poc_synth::synthesize_structured(
            parent(&out),
            &surface,
            &blueprint.config,
            &grounded,
            &env,
            n,
        )
        .await
    } else {
        poc_synth::synthesize(
            client.as_ref().context("missing synthesis client")?,
            parent(&out),
            &surface,
            &blueprint.config,
            &grounded,
            &env,
            n,
        )
        .await
    }
    .map_err(|error| ForgeError::VerificationFailed(env.redact(&format!("{error:#}"))))?;
    let mut receipt = poc_verify::build_receipt(
        output.run,
        surface.domain.clone(),
        blueprint.config.name,
        sha256(&blueprint.bytes),
        surface_hash,
        grounded.iter().map(|hit| (&hit.chunk).into()).collect(),
    );
    receipt.prospect_surface = Some(surface);
    receipt.vendor_track_name = blueprint
        .config
        .vendor
        .map(|track| track.name)
        .filter(|name| !name.is_empty());
    receipt.baseline_track_name = blueprint
        .config
        .baseline
        .map(|track| track.name)
        .filter(|name| !name.is_empty());
    fs::write(
        output.project.path().join("blueprint.toml"),
        blueprint.bytes,
    )?;
    let digest = poc_report::write_evidence_for(output.project.path(), &receipt, &out)?;
    env.scan(output.project.path())
        .map_err(|error| ForgeError::VerificationFailed(error.to_string()))?;
    fs::rename(output.project.path(), &out)?;
    println!(
        "Verified live  {}\nSynthesis attempts  {}\nReceipt SHA-256  {digest}",
        out.display(),
        output.attempts
    );
    if args.open {
        open_card(&out.join("evidence.html"))?;
    }
    Ok(())
}
fn open_card(path: &Path) -> Result<()> {
    let path = std::path::absolute(path)?;
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        })
    };
    command
        .arg(path)
        .spawn()
        .context("opening the Evidence Card in the system browser")?;
    Ok(())
}
async fn verify(dir: PathBuf, selection: Option<String>, trials: u16) -> Result<()> {
    let embedded = dir.join("blueprint.toml");
    let selection = selection
        .as_deref()
        .unwrap_or_else(|| embedded.to_str().unwrap_or_default());
    let blueprint = Blueprint::load(selection).map_err(configuration)?;
    let env = openrouter::verification_env(&blueprint.config).map_err(configuration)?;
    let mut surface = ProspectSurface::default();
    let receipt_path = dir.join("receipt.json");
    if receipt_path.try_exists()? {
        let receipt: BenchReceipt = serde_json::from_slice(&fs::read(receipt_path)?)?;
        ensure!(
            receipt.blueprint_sha256 == sha256(&blueprint.bytes)
                && receipt.file_sha256 == poc_verify::project_paths(&dir)?,
            ForgeError::VerificationFailed(
                "receipt does not match blueprint or project files".into()
            )
        );
        if let Some(recorded) = receipt.prospect_surface {
            ensure!(
                receipt.surface_sha256 == sha256(serde_json::to_vec_pretty(&recorded)?),
                ForgeError::VerificationFailed("receipt surface digest does not match".into())
            );
            surface = recorded;
        } else {
            surface.domain = receipt.prospect_domain;
            surface.technical_urls = receipt
                .grounded_chunks
                .into_iter()
                .map(|chunk| chunk.url)
                .collect();
        }
    }
    let run = poc_verify::verify(&dir, &surface, &blueprint.config, usize::from(trials), &env)
        .await
        .map_err(|error| ForgeError::VerificationFailed(env.redact(&format!("{error:#}"))))?;
    println!("{}", serde_json::to_string_pretty(&run.tracks)?);
    Ok(())
}
async fn run() -> Result<()> {
    match Cli::parse().command {
        Action::Run(args) => forge(args).await?,
        Action::Doctor {
            selection,
            source,
            openrouter,
        } => {
            ensure!(
                selection.is_none() || source.blueprint.is_none(),
                "choose one doctor blueprint"
            );
            doctor(
                selection
                    .or(source.blueprint)
                    .as_deref()
                    .unwrap_or("showdown"),
                openrouter,
            )
            .await?;
        }
        Action::Probe { domain, flags, out } => {
            let domain = poc_probe::normalize_domain(&domain).map_err(configuration)?;
            let (surface, cache) = discover(&domain, flags).await?;
            print_surface(&surface);
            println!("Index  {}", cache.display());
            if let Some(out) = out {
                write_atomic(&out, &serde_json::to_vec_pretty(&surface)?)?;
                println!("Surface  {}", out.display());
            }
        }
        Action::Search {
            index,
            query,
            legacy_index,
            legacy_query,
            top_k,
            json,
        } => {
            let index = index
                .or(legacy_index)
                .context("supply a domain or index directory")
                .map_err(configuration)?;
            let query = query
                .or(legacy_query)
                .context("supply a search query")
                .map_err(configuration)?;
            ensure!(!query.trim().is_empty(), "query must not be empty");
            let index =
                if Path::new(&index).is_dir() || poc_probe::normalize_domain(&index).is_err() {
                    PathBuf::from(index)
                } else {
                    default_cache(&poc_probe::normalize_domain(&index)?)
                };
            let results = poc_index::query_index(&index, &query, usize::from(top_k))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            } else {
                print_hits(&results);
            }
        }
        Action::Verify {
            dir,
            legacy_dir,
            source,
            trials,
        } => {
            verify(
                dir.or(legacy_dir)
                    .context("supply a project directory")
                    .map_err(configuration)?,
                source.blueprint,
                trials,
            )
            .await?
        }
    }
    Ok(())
}
#[tokio::main]
async fn main() -> ExitCode {
    if let Err(error) = run().await {
        eprintln!("{error:#}");
        return ExitCode::from(
            error
                .downcast_ref::<ForgeError>()
                .map_or(1, ForgeError::exit_code),
        );
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_uses_the_positional_domain_and_new_defaults() -> Result<()> {
        let cli = Cli::try_parse_from(["poc-forge", "run", "reo.dev"])?;
        let Action::Run(args) = cli.command else {
            bail!("expected run")
        };
        assert_eq!(args.domain.as_deref(), Some("reo.dev"));
        assert_eq!(args.trials, 8);
        assert_eq!(
            default_cache("reo.dev"),
            Path::new(".poc-forge/cache/reo-dev")
        );
        assert!(args.source.blueprint.is_none());
        Ok(())
    }

    #[test]
    fn legacy_cli_flags_still_parse() -> Result<()> {
        let cli = Cli::try_parse_from([
            "poc-forge",
            "forge",
            "--prospect",
            "reo.dev",
            "--vendor",
            "github",
            "--trials",
            "5",
            "--openrouter",
        ])?;
        let Action::Run(args) = cli.command else {
            bail!("expected forge alias")
        };
        assert_eq!(args.prospect.as_deref(), Some("reo.dev"));
        assert_eq!(args.source.blueprint.as_deref(), Some("github"));
        assert!(args.openrouter);
        for argv in [
            &["poc-forge", "verify", "--dir", "demo", "--vendor", "github"][..],
            &["poc-forge", "verify", "demo"][..],
            &[
                "poc-forge",
                "search",
                "--index",
                "cache",
                "--query",
                "schema",
            ][..],
            &["poc-forge", "search", "reo.dev", "schema", "-k", "3"][..],
            &["poc-forge", "doctor", "--vendor", "github"][..],
            &["poc-forge", "doctor", "showdown"][..],
        ] {
            Cli::try_parse_from(argv)?;
        }
        Ok(())
    }

    #[test]
    fn showdown_declares_both_runtime_keys() -> Result<()> {
        let blueprint = Blueprint::load("showdown")?;
        assert_eq!(blueprint.config.tracks(), &["baseline", "vendor"]);
        assert_eq!(
            blueprint
                .config
                .required_vars()
                .into_iter()
                .collect::<Vec<_>>(),
            ["GEMINI_API_KEY", "GROQ_API_KEY"]
        );
        Ok(())
    }
}
