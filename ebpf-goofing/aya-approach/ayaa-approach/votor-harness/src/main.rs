//! votor-harness: Measurement harness for Agave banking_stage
//! vs Votor per-round timing budgets (Alpenglow paper, Figure 2).
//!
//! # What this does
//! Runs N simulated "pipeline rounds" that mirror the six phases of
//! Agave's banking_stage → consume_worker pipeline:
//!
//!   receive_ingress → deserialize_verify → cost_model_schedule
//!   → execute_transactions → record_poh → commit_bank
//!
//! Every phase is wrapped in a tracing span.  Launch tokio-console in a
//! separate terminal before running this program to observe which async
//! task is responsible for latency spikes.
//!
//! # Running
//!
//!   # Install tokio-console (once)
//!   cargo install tokio-console
//!
//!   # Terminal 1: run the harness with console support
//!   TOKIO_CONSOLE_BIND=127.0.0.1:6669 cargo run --bin votor-harness -- --console
//!
//!   # Terminal 2: attach the console
//!   tokio-console http://127.0.0.1:6669
//!
//!   # Or run without console (plain tracing output)
//!   cargo run --bin votor-harness
//!
//!   # High-jitter stress run
//!   cargo run --bin votor-harness -- --mode high-jitter --rounds 500

mod budgets;
mod metrics;
mod pipeline;
mod reporter;

use clap::{Arg, Command};
use colored::*;
use metrics::{JitterLog, PhaseHistograms, RoundTripHistogram};
use pipeline::{JitterKind, PipelineConfig, run_round};
use reporter::{print_jitter_summary, print_phase_table, print_roundtrip_table, print_votor_parameters};
use std::collections::HashMap;
use tracing::info_span;
use tracing::info;
use tracing::Instrument;

// ── CLI ────────────────────────────────────────────────────────────────────────

#[derive(Debug)]
struct Args {
    rounds: usize,
    mode: Mode,
    console: bool,
    warmup: usize,
}

#[derive(Debug)]
enum Mode {
    Quiet,
    Default,
    HighJitter,
}

fn parse_args() -> Args {
    let matches = Command::new("votor-harness")
        .about("Measures Agave banking_stage pipeline latency vs Votor round budgets")
        .arg(Arg::new("rounds")
            .long("rounds")
            .default_value("200")
            .help("Number of pipeline rounds to simulate"))
        .arg(Arg::new("mode")
            .long("mode")
            .default_value("default")
            .help("Jitter mode: quiet | default | high-jitter"))
        .arg(Arg::new("console")
            .long("console")
            .action(clap::ArgAction::SetTrue)
            .help("Enable tokio-console tracing subscriber"))
        .arg(Arg::new("warmup")
            .long("warmup")
            .default_value("20")
            .help("Warmup rounds (excluded from stats)"))
        .get_matches();

    let rounds: usize = matches.get_one::<String>("rounds").unwrap().parse().unwrap();
    let warmup: usize = matches.get_one::<String>("warmup").unwrap().parse().unwrap();
    let console = matches.get_flag("console");
    let mode = match matches.get_one::<String>("mode").unwrap().as_str() {
        "quiet"       => Mode::Quiet,
        "high-jitter" => Mode::HighJitter,
        _             => Mode::Default,
    };

    Args { rounds, mode, console, warmup }
}

// ── Tracing setup ──────────────────────────────────────────────────────────────

fn setup_tracing(console: bool) {
    if console {
        // tokio-console requires TOKIO_UNSTABLE and the console-subscriber.
        // It exposes a gRPC endpoint that the `tokio-console` CLI connects to.
        console_subscriber::init();
        eprintln!("{}", "tokio-console subscriber active — connect with: tokio-console http://127.0.0.1:6669".cyan());
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::from_default_env()
                    .add_directive("votor_harness=info".parse().unwrap())
                    .add_directive("warn".parse().unwrap()),
            )
            .init();
    }
}

// ── Main ───────────────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() {
    let args = parse_args();
    setup_tracing(args.console);

    let cfg = match args.mode {
        Mode::Quiet      => PipelineConfig::quiet(),
        Mode::Default    => PipelineConfig::default(),
        Mode::HighJitter => PipelineConfig::high_jitter(),
    };

    print_votor_parameters();

    println!("{}", format!(
        "Running {} rounds ({} warmup) in {:?} mode  [{} tx/round]",
        args.rounds, args.warmup, args.mode, cfg.tx_count
    ).cyan());
    println!();

    // ── Phase names ────────────────────────────────────────────────────────────
    let phase_names: &[&'static str] = &[
        "receive_ingress",
        "deserialize_verify",
        "cost_model_schedule",
        "execute_transactions",
        "record_poh",
        "commit_bank",
    ];

    let mut phase_hist = PhaseHistograms::new(phase_names);
    let mut rt_hist    = RoundTripHistogram::new();
    let mut jitter_logs: HashMap<&'static str, JitterLog> = phase_names
        .iter()
        .map(|&n| (n, JitterLog::new()))
        .collect();
    let mut all_events: Vec<(String, JitterKind, u64)> = Vec::new();


    // ── Warmup ─────────────────────────────────────────────────────────────────
    info!("warming up ({} rounds)…", args.warmup);
    for _ in 0..args.warmup {
        let _ = run_round(&cfg)
            .instrument(info_span!("pipeline_round_warmup"))
            .await;
    }

    // ── Measurement rounds ─────────────────────────────────────────────────────
    info!("measuring {} rounds…", args.rounds);

    for round in 0..args.rounds {
        let result = run_round(&cfg)
            .instrument(info_span!("pipeline_round", round))
            .await;

        // Record per-phase timings
        phase_hist.record("receive_ingress",      result.receive_us);
        phase_hist.record("deserialize_verify",   result.deserialize_us);
        phase_hist.record("cost_model_schedule",  result.cost_model_us);
        phase_hist.record("execute_transactions", result.execute_us);
        phase_hist.record("record_poh",           result.record_us);
        phase_hist.record("commit_bank",          result.commit_us);
        rt_hist.record(result.total_us);

        // Record jitter against budget
        for b in budgets::all_budgets() {
            let measured = match b.name {
                "receive_ingress"      => result.receive_us,
                "deserialize_verify"   => result.deserialize_us,
                "cost_model_schedule"  => result.cost_model_us,
                "execute_transactions" => result.execute_us,
                "record_poh"           => result.record_us,
                "commit_bank"          => result.commit_us,
                _ => 0,
            };
            if let Some(log) = jitter_logs.get_mut(b.name) {
                log.record(measured, b.budget_us);
            }
        }

        // Collect jitter events
        for ev in result.jitter_sources {
            all_events.push((ev.phase.to_string(), ev.kind, ev.extra_us));
        }

        // Progress dots
        if round % (args.rounds / 10).max(1) == 0 {
            eprint!(".");
        }
    }
    eprintln!(" done.");

    // ── Output ─────────────────────────────────────────────────────────────────
    print_phase_table(&phase_hist, &jitter_logs);
    print_roundtrip_table(&rt_hist, budgets::LEADER_SEND_DEADLINE_MS * 1_000, "Leader send window");
    print_jitter_summary(&jitter_logs, &all_events);

    // Final verdict
    let pipeline_p99 = rt_hist.p99();
    let budget_us    = budgets::LEADER_SEND_DEADLINE_MS * 1_000;
    println!();
    if pipeline_p99 <= budget_us {
        println!("{}", format!(
            "✓ p99 pipeline ({} µs) fits within the {} µs Votor leader-send budget",
            pipeline_p99, budget_us
        ).green().bold());
    } else {
        let excess = pipeline_p99 - budget_us;
        println!("{}", format!(
            "✗ p99 pipeline ({} µs) EXCEEDS Votor leader-send budget by {} µs ({:.1}%)",
            pipeline_p99, excess,
            excess as f64 / budget_us as f64 * 100.0
        ).red().bold());
        println!("  → Identify the slowest phase above and reduce its jitter sources.");
    }

    println!("\n{}", "Tip: re-run with --console and attach tokio-console to trace task delays live.".dimmed());
    println!("{}", "     TOKIO_CONSOLE_BIND=127.0.0.1:6669 cargo run -- --console".dimmed());
}
