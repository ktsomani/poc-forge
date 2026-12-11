use poc_core::{BenchReceipt, TrackStats, TrialRecord, sha256};
use std::{
    fmt::{self, Write},
    fs,
    path::Path,
};

const VENDOR: &str = "#2dd4bf";
const BASELINE: &str = "#f59e0b";

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn markdown(text: &str) -> String {
    escape(text).replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn track_name<'a>(receipt: &'a BenchReceipt, track: &str) -> &'a str {
    if track == "baseline" {
        receipt.baseline_track_name.as_deref().unwrap_or("Baseline")
    } else {
        receipt
            .vendor_track_name
            .as_deref()
            .unwrap_or(&receipt.vendor_name)
    }
}
fn track_color(track: &str) -> &'static str {
    if track == "baseline" {
        BASELINE
    } else {
        VENDOR
    }
}

fn percentage(rate: Option<f64>) -> String {
    rate.map_or_else(
        || "Unavailable".into(),
        |rate| format!("{:.1}%", rate * 100.0),
    )
}
fn cost(track: &TrackStats) -> String {
    if track.zero_tariff == Some(true) {
        return "Public / Free".into();
    }
    match (track.est_cost_per_1k_usd, track.cost_per_1000_usd) {
        (None, Some(0.0)) if track.zero_tariff.is_none() => "Public / Free".into(),
        (Some(cost), _) => format!("${cost:.4} / 1k (est. tariff)"),
        (None, Some(cost)) => format!("${cost:.4} / 1k (reported)"),
        _ => "Unavailable".into(),
    }
}
fn averages(prompt: Option<f64>, completion: Option<f64>) -> String {
    prompt.zip(completion).map_or_else(
        || "Unavailable".into(),
        |(prompt, completion)| format!("{prompt:.1} in / {completion:.1} out"),
    )
}
fn short(track: &TrackStats) -> [String; 6] {
    [
        format!("{:.1} ms", track.p50_ms),
        format!("{:.1} ms", track.p95_ms),
        percentage(Some(track.success_rate)),
        percentage(track.schema_pass_rate),
        averages(track.avg_prompt_tokens, track.avg_completion_tokens),
        cost(track),
    ]
}

fn chart(receipt: &BenchReceipt) -> Result<String, fmt::Error> {
    let mut svg = String::from(
        r#"<svg viewBox="0 0 760 280" role="img" aria-label="Trial latency distribution in milliseconds" xmlns="http://www.w3.org/2000/svg">"#,
    );
    let max = receipt
        .trials
        .iter()
        .map(|record| record.latency_ms)
        .fold(1.0, f64::max);
    for tick in 0..=4 {
        let y = 225.0 - 47.0 * f64::from(tick);
        write!(
            svg,
            r##"<path d="M72 {y}H738" stroke="#303d51"/><text x="64" y="{y}" text-anchor="end" dominant-baseline="middle">{:.0}</text>"##,
            max * f64::from(tick) / 4.0
        )?;
    }
    svg.push_str(r#"<text x="72" y="20">Latency (ms)</text><text x="400" y="260" text-anchor="middle">Trials sorted from fastest to slowest</text>"#);
    for track in &receipt.tracks {
        let color = track_color(&track.track);
        let mut latency: Vec<_> = receipt
            .trials
            .iter()
            .filter(|record| record.track == track.track)
            .map(|record| record.latency_ms)
            .collect();
        latency.sort_by(f64::total_cmp);
        let width = latency.len().saturating_sub(1).max(1) as f64;
        let mut points = String::new();
        for (i, value) in latency.iter().enumerate() {
            let x = 72.0 + 666.0 * i as f64 / width;
            let y = 225.0 - 188.0 * value / max;
            write!(points, "{x:.2},{y:.2} ")?;
            if latency.len() <= 35 {
                write!(
                    svg,
                    r#"<circle cx="{x:.2}" cy="{y:.2}" r="3" fill="{color}"/>"#
                )?;
            }
        }
        write!(
            svg,
            r#"<polyline points="{points}" fill="none" stroke="{color}" stroke-width="2.5"/>"#
        )?;
    }
    svg.push_str("</svg>");
    Ok(svg)
}

fn render_html(receipt: &BenchReceipt, receipt_sha: &str) -> Result<String, fmt::Error> {
    let mut html = String::from(include_str!("card_start.html"));
    write!(
        html,
        "<header><p class=\"badge\">VERIFIED LIVE — 0 MOCKS</p><h1>{}</h1><p class=\"vendor\">{}</p><p class=\"muted\">{}</p></header><main>",
        escape(&receipt.prospect_domain),
        escape(&receipt.vendor_name),
        receipt.timestamp_utc.format("%Y-%m-%d %H:%M UTC")
    )?;
    if let Some(delta) = &receipt.comparison {
        let vendor = receipt.tracks.iter().find(|track| track.track == "vendor");
        let schema = percentage(vendor.and_then(|track| track.schema_pass_rate));
        let cost = delta
            .cost_delta_pct
            .map_or_else(|| "Unavailable".into(), |value| format!("{value:+.1}%"));
        html.push_str("<section class=\"delta\"><h2>Executive Delta Strip</h2><dl class=\"kpis\">");
        for (label, stat) in [
            ("Vendor p95 speedup", format!("{:.2}×", delta.p95_speedup)),
            ("JSON schema pass rate", schema),
            ("Est. cost / 1k delta", cost),
            ("Trials verified", receipt.trials.len().to_string()),
        ] {
            write!(html, "<div><dt>{label}</dt><dd>{stat}</dd></div>")?;
        }
        html.push_str("</dl></section>");
    }
    let title = if receipt.baseline_vs_vendor.is_some() || receipt.comparison.is_some() {
        "Baseline vs. Vendor"
    } else {
        "Benchmark results"
    };
    write!(
        html,
        "<section><h2>{title}</h2><div class=\"scroll\"><table class=\"metrics\"><thead><tr><th>Metric</th>"
    )?;
    for track in receipt.tracks.iter().rev() {
        write!(
            html,
            "<th><span class=\"{}\">{}</span></th>",
            escape(&track.track),
            escape(track_name(receipt, &track.track))
        )?;
    }
    html.push_str("</tr></thead><tbody>");
    for (index, label) in [
        "p50 latency",
        "p95 latency",
        "HTTP success",
        "JSON schema pass rate",
        "Avg. tokens per trial",
        "Cost per 1k calls",
    ]
    .iter()
    .enumerate()
    {
        write!(html, "<tr><th>{label}</th>")?;
        for track in receipt.tracks.iter().rev() {
            write!(html, "<td>{}</td>", escape(&short(track)[index]))?;
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div></section><section><h2>Latency distribution</h2><div class=\"legend\">");
    for track in receipt.tracks.iter().rev() {
        write!(
            html,
            "<span class=\"{}\">● {}</span>",
            escape(&track.track),
            escape(track_name(receipt, &track.track))
        )?;
    }
    write!(html, "</div>{}</section>", chart(receipt)?)?;
    html.push_str("<section><h2>Grounded technical sources</h2><div class=\"scroll\"><table><thead><tr><th>Heading</th><th>Source</th><th>SHA-256</th></tr></thead><tbody>");
    for citation in &receipt.grounded_chunks {
        let url = escape(citation.url.as_str());
        let source = if matches!(citation.url.scheme(), "http" | "https") {
            format!("<a href=\"{url}\" rel=\"noreferrer\">{url}</a>")
        } else {
            url
        };
        write!(
            html,
            "<tr><td>{}</td><td>{source}</td><td><code>{}</code></td></tr>",
            escape(&citation.heading),
            escape(&citation.sha256)
        )?;
    }
    html.push_str("</tbody></table></div></section><section><h2>Live response samples</h2>");
    for track in receipt.tracks.iter().rev() {
        for record in receipt
            .trials
            .iter()
            .filter(|trial| trial.track == track.track)
            .take(2)
        {
            write!(
                html,
                "<h3>{} · Trial {}</h3>{}",
                escape(track_name(receipt, &track.track)),
                record.trial,
                render_sample(record)?
            )?;
        }
    }
    write!(
        html,
        "</section></main><footer><p>SHA-256 of receipt.json</p><code>{}</code></footer></body></html>",
        escape(receipt_sha)
    )?;
    Ok(html)
}

fn render_sample(record: &TrialRecord) -> Result<String, fmt::Error> {
    let schema = match record.schema_valid {
        Some(true) => "Schema PASS",
        Some(false) => "Schema FAIL",
        None => "Schema unavailable",
    };
    let tokens = record
        .prompt_tokens
        .zip(record.completion_tokens)
        .map_or_else(
            || "tokens unavailable".into(),
            |(prompt, completion)| format!("{} tokens", prompt.saturating_add(completion)),
        );
    let preview = serde_json::from_str::<serde_json::Value>(&record.sample_preview)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .unwrap_or_else(|| record.sample_preview.clone());
    let mut html = String::new();
    write!(
        html,
        "<p class=\"sample-meta\"><span>HTTP {}</span> · <span>{schema}</span> · <span>{:.1} ms</span> · <span>{tokens}</span></p><pre>{}</pre>",
        record.status,
        record.latency_ms,
        escape(&preview)
    )?;
    Ok(html)
}

fn render_brief(receipt: &BenchReceipt, digest: &str, output: &Path) -> Result<String, fmt::Error> {
    let domain = markdown(&receipt.prospect_domain);
    let vendor = receipt.tracks.iter().find(|track| track.track == "vendor");
    let baseline = receipt
        .tracks
        .iter()
        .find(|track| track.track == "baseline");
    let p95 = receipt
        .comparison
        .as_ref()
        .map(|delta| {
            format!(
                "{:.2}× p95 speedup and {:.2}× p50 speedup",
                delta.p95_speedup, delta.p50_speedup
            )
        })
        .or_else(|| vendor.map(|track| format!("{:.1} ms p95 latency", track.p95_ms)))
        .unwrap_or_else(|| "Latency unavailable".into());
    let schema = percentage(vendor.and_then(|track| track.schema_pass_rate));
    let vendor_cost = vendor.map_or_else(|| "Unavailable".into(), cost);
    let mut brief = format!(
        "Hi team, we completed the live technical evaluation for {domain}.  \n{} recorded {p95}{}.  \nJSON schema accuracy was {schema} for the vendor{}.  \nVendor cost per 1k calls was {vendor_cost}{}. The receipt and Evidence Card are ready for review.\n\n",
        markdown(track_name(receipt, "vendor")),
        baseline.map_or_else(String::new, |_| format!(
            " versus {}",
            markdown(track_name(receipt, "baseline"))
        )),
        baseline.map_or_else(String::new, |track| format!(
            " and {} for the baseline",
            percentage(track.schema_pass_rate)
        )),
        baseline.map_or_else(String::new, |track| format!(" versus {}", cost(track))),
    );
    brief.push_str("## Benchmark comparison\n\n| Track | p50 | p95 | HTTP success | Schema pass | Average tokens | Cost |\n| --- | --- | --- | --- | --- | --- | --- |\n");
    for track in receipt.tracks.iter().rev() {
        writeln!(
            brief,
            "| {} | {} |",
            markdown(track_name(receipt, &track.track)),
            short(track).join(" | ")
        )?;
    }
    brief.push_str("\n## Discovered technical surface\n\n");
    if let Some(surface) = &receipt.prospect_surface {
        writeln!(
            brief,
            "- {} OpenAPI operations and {} indexed chunks.",
            surface.openapi_endpoints.len(),
            surface.indexed_chunks
        )?;
        if !surface.auth_mechanisms.is_empty() {
            writeln!(
                brief,
                "- Authentication · {}",
                markdown(&surface.auth_mechanisms.join(", "))
            )?;
        }
        for endpoint in surface.openapi_endpoints.iter().take(5) {
            writeln!(
                brief,
                "- {} {}",
                markdown(&endpoint.method),
                markdown(&endpoint.path)
            )?;
        }
        for endpoint in &surface.mcp_endpoints {
            writeln!(brief, "- MCP · {}", markdown(endpoint.as_str()))?;
        }
    } else {
        writeln!(
            brief,
            "- Prospect · {domain}\n- Vendor · {}\n- Grounded sources · {}\n- Verified trials · {}\n- Wall-clock duration · {:.1} ms",
            markdown(&receipt.vendor_name),
            receipt.grounded_chunks.len(),
            receipt.trials.len(),
            receipt.elapsed_ms
        )?;
    }
    let trials = receipt.tracks.first().map_or(5, |track| {
        receipt
            .trials
            .iter()
            .filter(|trial| trial.track == track.track)
            .count()
    });
    writeln!(
        brief,
        "\n## Reproduce\n\n```shell\npoc-forge verify \"{}\" --trials {trials}\n```\n\nReceipt SHA-256 · \x60{digest}\x60",
        output.display().to_string().replace('"', "\\\"")
    )?;
    Ok(brief)
}

pub fn write_evidence(dir: &Path, receipt: &BenchReceipt) -> anyhow::Result<String> {
    write_evidence_for(dir, receipt, dir)
}

pub fn write_evidence_for(
    dir: &Path,
    receipt: &BenchReceipt,
    destination: &Path,
) -> anyhow::Result<String> {
    let data = serde_json::to_vec_pretty(receipt)?;
    let digest = sha256(&data);
    let html = render_html(receipt, &digest)?;
    fs::write(dir.join("receipt.json"), data)?;
    fs::write(dir.join("evidence.html"), html)?;
    fs::write(
        dir.join("AE_BRIEF.md"),
        render_brief(receipt, &digest, destination)?,
    )?;
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poc_core::{BaselineDelta, TrackStats, TrialRecord};

    #[test]
    fn card_escapes_samples_and_stamps_the_receipt() -> anyhow::Result<()> {
        let empty = serde_json::from_value(serde_json::json!("2026-01-01T00:00:00Z"))?;
        let vendor = TrackStats {
            track: "vendor".into(),
            p50_ms: 1.0,
            p95_ms: 1.0,
            p99_ms: 1.0,
            mean_ms: 1.0,
            success_rate: 1.0,
            cost_per_1000_usd: Some(0.0),
            ..Default::default()
        };
        let receipt = BenchReceipt {
            timestamp_utc: empty,
            prospect_domain: "docs.invalid".into(),
            vendor_name: "A & B".into(),
            blueprint_sha256: sha256("blueprint"),
            surface_sha256: sha256("surface"),
            grounded_chunks: Vec::new(),
            elapsed_ms: 2.0,
            tracks: vec![vendor],
            baseline_vs_vendor: Some(BaselineDelta {
                p50_ms: 0.0,
                p95_ms: 0.0,
                p99_ms: 0.0,
                success_rate: 0.0,
                cost_per_1000_usd: Some(0.0),
            }),
            comparison: None,
            prospect_surface: None,
            vendor_track_name: None,
            baseline_track_name: None,
            trials: vec![TrialRecord {
                track: "vendor".into(),
                trial: 1,
                status: 200,
                latency_ms: 1.0,
                bytes: 8,
                sha256: sha256("<script>"),
                sample_preview: "<script>".into(),
                cost_usd: Some(0.0),
                schema_valid: None,
                prompt_tokens: None,
                completion_tokens: None,
                estimated_cost_usd: None,
            }],
            file_sha256: Default::default(),
        };
        let serialized = serde_json::to_vec_pretty(&receipt)?;
        let digest = sha256(&serialized);
        let html = render_html(&receipt, &digest)?;
        assert!(html.contains(&digest));
        assert!(html.contains("A &amp; B"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("<svg"));
        assert!(html.contains("Baseline vs. Vendor"));
        assert_eq!(
            render_brief(&receipt, &digest, Path::new("demo"))?
                .lines()
                .filter(|line| line.starts_with("- "))
                .count(),
            5
        );
        Ok(())
    }
}
