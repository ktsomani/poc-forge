use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use poc_core::{
    BenchReceipt, CrawlConfig, ForgeError, ProspectSurface, ScoredChunk, VendorBlueprint, sha256,
};
use poc_probe::ProbeOptions;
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

#[derive(Subcommand)]
enum Action {
    /// Check local tooling, cache access, and credential readiness.
    Doctor {
        #[arg(long)]
        vendor: Option<PathBuf>,
        #[arg(long, help = "Check the saved OpenRouter key")]
        openrouter: bool,
    },
    /// Verify and index a prospect's public technical surface.
    Probe {
        domain: String,
        #[command(flatten)]
        flags: ProbeFlags,
        #[arg(long, default_value = "surface.json")]
        out: PathBuf,
    },
    /// Search a built technical index.
    Search {
        #[arg(long)]
        index: PathBuf,
        #[arg(long)]
        query: String,
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u16).range(1..=1000))]
        top_k: u16,
        #[arg(long)]
        json: bool,
    },
    /// Generate, audit, benchmark, and publish a Python project.
    Forge {
        #[arg(long)]
        prospect: String,
        #[arg(long)]
        vendor: PathBuf,
        #[command(flatten)]
        flags: ProbeFlags,
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=1000))]
        trials: u16,
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        synthesis: SynthesisFlags,
        #[arg(long, default_value = "forge-out")]
        out: PathBuf,
    },
    /// Rerun the static and live verification gates on a project.
    Verify {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        vendor: PathBuf,
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=1000))]
        trials: u16,
    },
}

#[derive(Args)]
struct SynthesisFlags {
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

fn blueprint(path: &Path) -> Result<(VendorBlueprint, String)> {
    let bytes = fs::read(path).with_context(|| format!("reading blueprint {}", path.display()))?;
    let blueprint = toml::from_str(std::str::from_utf8(&bytes)?)
        .map_err(anyhow::Error::from)
        .map_err(configuration)?;
    poc_verify::validate_blueprint(&blueprint).map_err(configuration)?;
    Ok((blueprint, sha256(bytes)))
}

fn default_cache() -> Result<PathBuf> {
    Ok(dirs::cache_dir()
        .context("OS cache directory unavailable; pass --cache-dir")?
        .join("poc-forge"))
}

async fn discover(domain: &str, flags: ProbeFlags) -> Result<(ProspectSurface, PathBuf)> {
    let domain = poc_probe::normalize_domain(domain).map_err(configuration)?;
    let cache = match flags.cache_dir {
        Some(path) => path,
        None => default_cache().map_err(configuration)?.join(&domain),
    };
    let surface = poc_probe::probe(&ProbeOptions {
        domain: &domain,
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

async fn doctor(vendor: Option<PathBuf>, check_openrouter: bool) -> Result<()> {
    let (uv, python) = tokio::join!(
        command_version("uv", &["--version"]),
        command_version(
            "python",
            &[
                "-c",
                "import sys; print(sys.version.split()[0]); sys.exit(sys.version_info < (3, 11))"
            ]
        )
    );
    let cache = default_cache().and_then(|path| {
        fs::create_dir_all(&path)?;
        tempfile::NamedTempFile::new_in(&path)?;
        Ok(path.display().to_string())
    });
    let synthesis = if check_openrouter {
        openrouter::readiness()
    } else {
        poc_synth::SynthClient::from_env().map(|_| "configured".to_owned())
    };
    let vendor_env = vendor.map(|path| {
        blueprint(&path).and_then(|(vendor, _)| {
            openrouter::verification_env(&vendor).map(|_| "configured".to_owned())
        })
    });
    let mut checks = vec![
        ("uv", uv),
        ("Python >=3.11", python),
        ("Cache", cache),
        ("Synthesis", synthesis),
    ];
    if let Some(readiness) = vendor_env {
        checks.push(("Vendor", readiness));
    }
    let mut ready = true;
    for (name, check) in checks {
        match check {
            Ok(detail) => println!("OK  {name}  {detail}"),
            Err(error) => {
                ready = false;
                println!("ERR {name}  {error:#}");
            }
        }
    }
    if !ready {
        return Err(ForgeError::Configuration("doctor found missing prerequisites".into()).into());
    }
    Ok(())
}

async fn forge(
    domain: String,
    path: PathBuf,
    flags: ProbeFlags,
    trials: u16,
    dry_run: bool,
    out: PathBuf,
    synthesis: SynthesisFlags,
) -> Result<()> {
    let n = usize::from(trials);
    let (blueprint, blueprint_hash) = blueprint(&path)?;
    let (surface, cache) = discover(&domain, flags).await?;
    let grounded = poc_synth::ground(&cache, &blueprint)?;
    if dry_run {
        println!(
            "{}  score {}/100  {} chunks",
            surface.domain, surface.surface_score, surface.indexed_chunks
        );
        print_hits(&grounded);
        match blueprint.estimated_cost(n) {
            Some(cost) => println!(
                "Estimated benchmark cost for {} requests: USD {cost:.4}",
                n * blueprint.tracks().len()
            ),
            None => println!(
                "Estimated benchmark cost for {} requests: unavailable (no complete per-request estimate)",
                n * blueprint.tracks().len()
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
    let (client, env) = if synthesis.openrouter {
        let client = openrouter::client(synthesis.replace_openrouter_key)
            .await
            .map_err(configuration)?;
        let env = client.runtime_env(&blueprint).map_err(configuration)?;
        (client, env)
    } else {
        let env = openrouter::verification_env(&blueprint).map_err(configuration)?;
        let client = poc_synth::SynthClient::from_env().map_err(configuration)?;
        (client, env)
    };
    let surface_hash = sha256(serde_json::to_vec_pretty(&surface)?);
    let output = poc_synth::synthesize(
        &client,
        parent(&out),
        &surface,
        &blueprint,
        &grounded,
        &env,
        n,
    )
    .await?;
    let receipt = poc_verify::build_receipt(
        output.run,
        surface.domain,
        blueprint.name,
        blueprint_hash,
        surface_hash,
        grounded.iter().map(|hit| (&hit.chunk).into()).collect(),
    );
    let digest = poc_report::write_evidence(output.project.path(), &receipt)?;
    env.scan(output.project.path())
        .map_err(|error| ForgeError::VerificationFailed(error.to_string()))?;
    // Renaming the temporary directory publishes all eight files together.
    fs::rename(output.project.path(), &out)?;
    println!(
        "Verified live  {}\nSynthesis attempts  {}\nReceipt SHA-256  {digest}",
        out.display(),
        output.attempts,
    );
    Ok(())
}

async fn verify(dir: PathBuf, vendor: PathBuf, trials: u16) -> Result<()> {
    let (blueprint, hash) = blueprint(&vendor)?;
    let env = openrouter::verification_env(&blueprint).map_err(configuration)?;
    let mut surface = ProspectSurface::default();
    let receipt_path = dir.join("receipt.json");
    if receipt_path.try_exists()? {
        let bytes = fs::read(receipt_path)?;
        let receipt: BenchReceipt = serde_json::from_slice(&bytes)?;
        ensure!(
            receipt.blueprint_sha256 == hash
                && receipt.file_sha256 == poc_verify::project_paths(&dir)?,
            ForgeError::VerificationFailed(
                "receipt does not match blueprint or project files".into()
            )
        );
        surface.domain = receipt.prospect_domain;
        surface.technical_urls = receipt
            .grounded_chunks
            .into_iter()
            .map(|chunk| chunk.url)
            .collect();
    }
    let run = poc_verify::verify(&dir, &surface, &blueprint, usize::from(trials), &env)
        .await
        .map_err(|error| ForgeError::VerificationFailed(env.redact(&format!("{error:#}"))))?;
    println!("{}", serde_json::to_string_pretty(&run.tracks)?);
    Ok(())
}

async fn run() -> Result<()> {
    match Cli::parse().command {
        Action::Doctor { vendor, openrouter } => doctor(vendor, openrouter).await?,
        Action::Probe { domain, flags, out } => {
            let (surface, cache) = discover(&domain, flags).await?;
            write_atomic(&out, &serde_json::to_vec_pretty(&surface)?)?;
            println!(
                "{}  score {}/100  {} indexed chunks\nIndex  {}\nSurface  {}",
                surface.domain,
                surface.surface_score,
                surface.indexed_chunks,
                cache.display(),
                out.display()
            );
        }
        Action::Search {
            index,
            query,
            top_k,
            json,
        } => {
            if query.trim().is_empty() {
                bail!("query must not be empty");
            }
            let results = poc_index::query_index(&index, &query, usize::from(top_k))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            } else {
                print_hits(&results);
            }
        }
        Action::Forge {
            prospect,
            vendor,
            flags,
            trials,
            dry_run,
            out,
            synthesis,
        } => forge(prospect, vendor, flags, trials, dry_run, out, synthesis).await?,
        Action::Verify {
            dir,
            vendor,
            trials,
        } => verify(dir, vendor, trials).await?,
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
