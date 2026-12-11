use poc_core::{BenchReceipt, sha256};
use std::{fmt::Write, fs, path::Path};

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn chart(receipt: &BenchReceipt) -> Result<String, std::fmt::Error> {
    let mut svg = String::from(
        r#"<svg viewBox="0 0 760 280" role="img" aria-label="Sorted trial latencies by track, milliseconds" xmlns="http://www.w3.org/2000/svg">"#,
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
            r##"<path d="M68 {y}H738" stroke="#303d51"/><text x="61" y="{y}" text-anchor="end" dominant-baseline="middle">{:.1}</text>"##,
            max * f64::from(tick) / 4.0
        )?;
    }
    svg.push_str(r#"<text x="68" y="20">Latency (ms)</text><text x="400" y="260" text-anchor="middle">Trials sorted from fastest to slowest</text>"#);
    for track in &receipt.tracks {
        let color = if track.track == "baseline" {
            "#a0aafc"
        } else {
            "#58e1b4"
        };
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
            let x = 68.0 + 670.0 * i as f64 / width;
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
            r#"<polyline points="{points}" fill="none" stroke="{color}" stroke-width="2"/>"#
        )?;
    }
    svg.push_str("</svg>");
    Ok(svg)
}

fn render_html(receipt: &BenchReceipt, receipt_sha: &str) -> Result<String, std::fmt::Error> {
    let mut html = String::from(include_str!("card_start.html"));
    write!(
        html,
        "<header><p class=\"badge\">VERIFIED LIVE — 0 MOCKS</p><h1>{}</h1><p class=\"vendor\">{}</p><p class=\"muted\">{}</p></header><main>",
        escape(&receipt.prospect_domain),
        escape(&receipt.vendor_name),
        receipt.timestamp_utc.to_rfc3339()
    )?;
    for track in &receipt.tracks {
        let label = if track.track == "baseline" {
            "Baseline"
        } else {
            "Vendor"
        };
        write!(
            html,
            "<section><h2>{label} benchmark</h2><dl class=\"kpis\">"
        )?;
        for (label, value) in [
            ("p50 latency", format!("{:.2} ms", track.p50_ms)),
            ("p95 latency", format!("{:.2} ms", track.p95_ms)),
            ("p99 latency", format!("{:.2} ms", track.p99_ms)),
            (
                "Success rate",
                format!("{:.1}%", track.success_rate * 100.0),
            ),
            (
                "Cost per 1k",
                format!("&#36;{:.4}", track.cost_per_1000_usd),
            ),
        ] {
            write!(html, "<div><dt>{label}</dt><dd>{value}</dd></div>")?;
        }
        html.push_str("</dl></section>");
    }
    if let Some(delta) = &receipt.baseline_vs_vendor {
        write!(
            html,
            "<section class=\"delta\"><h2>Baseline vs. Vendor</h2><p>Vendor minus baseline</p><dl class=\"kpis\">"
        )?;
        for (label, value) in [
            ("p50", format!("{:+.2} ms", delta.p50_ms)),
            ("p95", format!("{:+.2} ms", delta.p95_ms)),
            ("p99", format!("{:+.2} ms", delta.p99_ms)),
            (
                "Success rate",
                format!("{:+.1} pp", delta.success_rate * 100.0),
            ),
            (
                "Cost per 1k",
                format!("{:+.4} USD", delta.cost_per_1000_usd),
            ),
        ] {
            write!(html, "<div><dt>{label}</dt><dd>{value}</dd></div>")?;
        }
        html.push_str("</dl></section>");
    }
    write!(
        html,
        "<section><h2>Latency distribution</h2><div class=\"legend\"><span class=\"vendor\">● Vendor</span>{}</div>{}</section>",
        if receipt.baseline_vs_vendor.is_some() {
            "<span class=\"baseline\">● Baseline</span>"
        } else {
            ""
        },
        chart(receipt)?
    )?;
    html.push_str("<section><h2>Grounded Technical Sources</h2><div class=\"scroll\"><table><thead><tr><th>Heading</th><th>Source</th><th>SHA-256</th></tr></thead><tbody>");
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
    for track in &receipt.tracks {
        for record in receipt
            .trials
            .iter()
            .filter(|record| record.track == track.track && (200..300).contains(&record.status))
            .take(2)
        {
            write!(
                html,
                "<h3>{} · Trial {} · HTTP {}</h3><pre>{}</pre>",
                escape(&record.track),
                record.trial,
                record.status,
                escape(&record.sample_preview)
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

fn render_brief(receipt: &BenchReceipt) -> String {
    let prospect = escape(&receipt.prospect_domain);
    let vendor_name = escape(&receipt.vendor_name.replace(['\r', '\n'], " "));
    let trial_count = receipt.trials.len();
    let grounded = receipt.grounded_chunks.len();
    let vendor = receipt.tracks.iter().find(|track| track.track == "vendor");
    let performance = vendor.map_or_else(String::new, |track| {
        format!(
            "Vendor p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, and {:.1}% HTTP success.",
            track.p50_ms,
            track.p95_ms,
            track.p99_ms,
            track.success_rate * 100.0
        )
    });
    let economics = vendor.map_or_else(String::new, |track| {
        format!(
            "Vendor cost was ${:.4} per 1,000 requests.",
            track.cost_per_1000_usd
        )
    });
    let comparison = receipt.baseline_vs_vendor.as_ref().map_or_else(|| format!(
        "Receipt records response digests for {trial_count} live requests."),
        |delta| format!("Vendor minus baseline p95 was {:+.2} ms and cost was {:+.4} USD per 1,000 requests.", delta.p95_ms, delta.cost_per_1000_usd));
    format!(
        "# Technical brief\n\n- {prospect} benchmarked with {vendor_name}.\n- {grounded} indexed technical sources grounded the integration.\n- {performance}\n- {economics}\n- {comparison}\n\nReproduce with \x60uv run bench.py --trials 5\x60.\n"
    )
}

pub fn write_evidence(dir: &Path, receipt: &BenchReceipt) -> anyhow::Result<String> {
    let data = serde_json::to_vec_pretty(receipt)?;
    let digest = sha256(&data);
    let html = render_html(receipt, &digest)?;
    fs::write(dir.join("receipt.json"), data)?;
    fs::write(dir.join("evidence.html"), html)?;
    fs::write(dir.join("AE_BRIEF.md"), render_brief(receipt))?;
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
            cost_per_1000_usd: 0.0,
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
                cost_per_1000_usd: 0.0,
            }),
            trials: vec![TrialRecord {
                track: "vendor".into(),
                trial: 1,
                status: 200,
                latency_ms: 1.0,
                bytes: 8,
                sha256: sha256("<script>"),
                sample_preview: "<script>".into(),
                cost_usd: 0.0,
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
            render_brief(&receipt)
                .lines()
                .filter(|line| line.starts_with("- "))
                .count(),
            5
        );
        Ok(())
    }
}
