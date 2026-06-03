//! Formats the comparison table: Votor budget vs measured p50/p95/p99.

use crate::budgets::all_budgets;
use crate::metrics::{JitterLog, PhaseHistograms, RoundTripHistogram};
use crate::pipeline::JitterKind;
use colored::*;
use comfy_table::{Cell, Color, ContentArrangement, Table};
use std::collections::HashMap;

fn pass_fail_cell(measured: u64, budget: u64) -> Cell {
    if measured <= budget {
        Cell::new("PASS").fg(Color::Green)
    } else {
        let overrun_pct = (measured as f64 / budget as f64 - 1.0) * 100.0;
        Cell::new(format!("FAIL +{:.0}%", overrun_pct)).fg(Color::Red)
    }
}

pub fn print_phase_table(
    histograms: &PhaseHistograms,
    jitter_logs: &HashMap<&'static str, JitterLog>,
) {
    let budgets = all_budgets();

    println!("\n{}", "═══ Votor Phase Budget vs Measured Latency ═══".bold());

    let mut table = Table::new();
    table.set_content_arrangement(ContentArrangement::Dynamic);
    table.set_header(vec![
        Cell::new("Phase").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("Budget (µs)").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("p50 (µs)").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("p95 (µs)").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("p99 (µs)").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("max (µs)").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("p99 verdict").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("Threatens").add_attribute(comfy_table::Attribute::Bold),
        Cell::new("Overrun %").add_attribute(comfy_table::Attribute::Bold),
    ]);

    for b in &budgets {
        let p50 = histograms.p50(b.name);
        let p95 = histograms.p95(b.name);
        let p99 = histograms.p99(b.name);
        let max = histograms.max(b.name);
        let overrun_rate = jitter_logs
            .get(b.name)
            .map(|j| j.overrun_rate() * 100.0)
            .unwrap_or(0.0);

        table.add_row(vec![
            Cell::new(b.name),
            Cell::new(b.budget_us),
            Cell::new(p50),
            Cell::new(p95),
            Cell::new(p99),
            Cell::new(max),
            pass_fail_cell(p99, b.budget_us),
            Cell::new(b.threatens),
            Cell::new(format!("{:.1}%", overrun_rate)),
        ]);
    }

    println!("{table}");
}

pub fn print_roundtrip_table(
    rt: &RoundTripHistogram,
    votor_budget_us: u64,
    label: &str,
) {
    println!("\n{}", format!("═══ Round-Trip Pipeline ({})", label).bold());

    let mut table = Table::new();
    table.set_content_arrangement(ContentArrangement::Dynamic);
    table.set_header(vec![
        Cell::new("Metric"),
        Cell::new("Measured (µs)"),
        Cell::new("Votor budget (µs)"),
        Cell::new("Verdict"),
    ]);

    for (label, val) in [
        ("p50", rt.p50()),
        ("p95", rt.p95()),
        ("p99", rt.p99()),
        ("max", rt.max()),
    ] {
        table.add_row(vec![
            Cell::new(label),
            Cell::new(val),
            Cell::new(votor_budget_us),
            pass_fail_cell(val, votor_budget_us),
        ]);
    }

    println!("{table}");
}

pub fn print_jitter_summary(
    jitter_logs: &HashMap<&'static str, JitterLog>,
    all_events: &[(String, JitterKind, u64)], // (phase, kind, extra_us)
) {
    println!("\n{}", "═══ Jitter Source Analysis ═══".bold());

    let mut cpu = 0usize;
    let mut alloc = 0usize;
    let mut io = 0usize;
    let mut cpu_total: u64 = 0;
    let mut alloc_total: u64 = 0;
    let mut io_total: u64 = 0;

    for (_, kind, extra) in all_events {
        match kind {
            JitterKind::CpuScheduling  => { cpu += 1; cpu_total += extra; }
            JitterKind::AllocatorPause => { alloc += 1; alloc_total += extra; }
            JitterKind::IoStall        => { io += 1; io_total += extra; }
        }
    }

    let total_events = cpu + alloc + io;
    let pct = |n: usize| {
        if total_events == 0 { 0.0 } else { n as f64 / total_events as f64 * 100.0 }
    };

    println!("  CPU scheduling jitter : {} events, avg +{:.0}µs each  ({:.1}% of events)",
        cpu,
        if cpu > 0 { cpu_total / cpu as u64 } else { 0 },
        pct(cpu));
    println!("  Allocator pauses      : {} events, avg +{:.0}µs each  ({:.1}% of events)",
        alloc,
        if alloc > 0 { alloc_total / alloc as u64 } else { 0 },
        pct(alloc));
    println!("  I/O stalls            : {} events, avg +{:.0}µs each  ({:.1}% of events)",
        io,
        if io > 0 { io_total / io as u64 } else { 0 },
        pct(io));
    println!();

    // Which phase has the worst overrun rate?
    let budgets = all_budgets();
    let worst = budgets.iter().max_by(|a, b| {
        let ra = jitter_logs.get(a.name).map(|j| j.overrun_rate()).unwrap_or(0.0);
        let rb = jitter_logs.get(b.name).map(|j| j.overrun_rate()).unwrap_or(0.0);
        ra.partial_cmp(&rb).unwrap()
    });
    if let Some(w) = worst {
        let rate = jitter_logs.get(w.name).map(|j| j.overrun_rate() * 100.0).unwrap_or(0.0);
        if rate > 0.0 {
            println!("  {} Worst offender: {} ({:.1}% of rounds exceeded budget)",
                "▶".yellow(),
                w.name.yellow().bold(),
                rate);
            println!("    This phase threatens: {}", w.threatens);
        }
    }
}

pub fn print_votor_parameters() {
    use crate::budgets::*;
    println!("\n{}", "═══ Votor Round Timing Parameters (Figure 2, Alpenglow paper) ═══".bold());
    println!("  Slot duration              : {} ms", SLOT_DURATION_MS);
    println!("  Leader send deadline       : {} ms  ← banking stage must finish by here", LEADER_SEND_DEADLINE_MS);
    println!("  Notarization deadline      : {} ms", NOTARIZATION_DEADLINE_MS);
    println!("  Fast-finalization deadline : {} ms", FAST_FINALIZATION_DEADLINE_MS);
    println!("  Slow-finalization deadline : {} ms  (full slot)", SLOW_FINALIZATION_DEADLINE_MS);
    println!("  Pipeline budget total      : {} µs  ({} ms)",
        TOTAL_PIPELINE_BUDGET_US, TOTAL_PIPELINE_BUDGET_US / 1_000);
    println!();
}
