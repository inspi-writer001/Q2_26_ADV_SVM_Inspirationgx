//! Simulated banking-stage pipeline.
//!
//! Each async task mirrors an actual Agave phase:
//!   receive_ingress  →  deserialize_verify  →  cost_model_schedule
//!   →  execute_transactions  →  record_poh  →  commit_bank
//!
//! We use tokio::time::sleep to simulate realistic baseline latency, plus
//! optional random jitter that represents CPU scheduling preemption,
//! I/O stalls, and allocator pauses — the three jitter sources the
//! assignment asks us to diagnose.
//!
//! Every phase is wrapped in a `tracing::instrument` span so tokio-console
//! can show which task is delaying others.

use crate::budgets;
use rand::Rng;
use std::time::{Duration, Instant};
use tokio::time::sleep;
use tracing::{Instrument, instrument, warn};

/// Configuration for one simulated run.
#[derive(Debug, Clone)]
pub struct PipelineConfig {
    /// Number of simulated transactions per round.
    pub tx_count: usize,

    /// Inject CPU scheduling jitter (random extra delay, 0–jitter_max_us µs).
    pub cpu_jitter_max_us: u64,

    /// Occasionally inject an allocator pause (probability 0–1).
    pub alloc_pause_prob: f64,

    /// Occasionally inject an I/O stall (probability 0–1).
    pub io_stall_prob: f64,

    /// Allocator pause duration when triggered.
    pub alloc_pause_us: u64,

    /// I/O stall duration when triggered.
    pub io_stall_us: u64,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            tx_count: 512,
            cpu_jitter_max_us: 2_000,   // up to 2 ms random scheduling jitter
            alloc_pause_prob: 0.05,     // 5 % chance of allocator pause per phase
            io_stall_prob: 0.03,        // 3 % chance of I/O stall per phase
            alloc_pause_us: 8_000,      // 8 ms allocator pause when triggered
            io_stall_us: 15_000,        // 15 ms I/O stall when triggered
        }
    }
}

impl PipelineConfig {
    /// High-jitter configuration to stress-test the pipeline.
    pub fn high_jitter() -> Self {
        Self {
            tx_count: 1024,
            cpu_jitter_max_us: 8_000,
            alloc_pause_prob: 0.15,
            io_stall_prob: 0.10,
            alloc_pause_us: 20_000,
            io_stall_us: 30_000,
        }
    }

    /// Quiet configuration to establish a baseline.
    pub fn quiet() -> Self {
        Self {
            tx_count: 256,
            cpu_jitter_max_us: 500,
            alloc_pause_prob: 0.01,
            io_stall_prob: 0.005,
            alloc_pause_us: 2_000,
            io_stall_us: 3_000,
        }
    }
}

/// Result of one pipeline round.
pub struct RoundResult {
    pub receive_us: u64,
    pub deserialize_us: u64,
    pub cost_model_us: u64,
    pub execute_us: u64,
    pub record_us: u64,
    pub commit_us: u64,
    pub total_us: u64,
    pub jitter_sources: Vec<JitterEvent>,
}

#[derive(Debug, Clone)]
pub struct JitterEvent {
    pub phase: &'static str,
    pub kind: JitterKind,
    pub extra_us: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitterKind {
    CpuScheduling,
    AllocatorPause,
    IoStall,
}

impl std::fmt::Display for JitterKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JitterKind::CpuScheduling => write!(f, "CPU scheduling"),
            JitterKind::AllocatorPause => write!(f, "Allocator pause"),
            JitterKind::IoStall => write!(f, "I/O stall"),
        }
    }
}

// ── Phase helpers ──────────────────────────────────────────────────────────────

/// Sleep for `base_us` then apply jitter according to the config.
/// Returns (actual elapsed µs, any jitter events that fired).
async fn run_phase(
    phase: &'static str,
    base_us: u64,
    cfg: &PipelineConfig,
) -> (u64, Vec<JitterEvent>) {
    let mut rng = rand::thread_rng();
    let mut events = Vec::new();

    let t0 = Instant::now();

    // Base latency for this phase
    sleep(Duration::from_micros(base_us)).await;

    // CPU scheduling jitter: random extra delay simulating OS preemption
    if cfg.cpu_jitter_max_us > 0 {
        let jitter: u64 = rng.gen_range(0..=cfg.cpu_jitter_max_us);
        if jitter > 0 {
            sleep(Duration::from_micros(jitter)).await;
            events.push(JitterEvent {
                phase,
                kind: JitterKind::CpuScheduling,
                extra_us: jitter,
            });
        }
    }

    // Allocator pause: infrequent but large delay simulating jemalloc GC
    if rng.gen_bool(cfg.alloc_pause_prob) {
        sleep(Duration::from_micros(cfg.alloc_pause_us)).await;
        events.push(JitterEvent {
            phase,
            kind: JitterKind::AllocatorPause,
            extra_us: cfg.alloc_pause_us,
        });
        warn!(phase, extra_us = cfg.alloc_pause_us, "allocator pause injected");
    }

    // I/O stall: simulates disk/network read blocking the thread
    if rng.gen_bool(cfg.io_stall_prob) {
        sleep(Duration::from_micros(cfg.io_stall_us)).await;
        events.push(JitterEvent {
            phase,
            kind: JitterKind::IoStall,
            extra_us: cfg.io_stall_us,
        });
        warn!(phase, extra_us = cfg.io_stall_us, "I/O stall injected");
    }

    let elapsed = t0.elapsed().as_micros() as u64;
    (elapsed, events)
}

// ── Phase functions (each one is a named tracing span for tokio-console) ──────

#[instrument(skip(cfg))]
async fn receive_ingress(cfg: &PipelineConfig) -> (u64, Vec<JitterEvent>) {
    // Base: proportional to packet count (~78 µs/512 packets baseline)
    let base = budgets::BUDGET_RECEIVE_US / 2;
    run_phase("receive_ingress", base, cfg).await
}

#[instrument(skip(cfg))]
async fn deserialize_verify(cfg: &PipelineConfig) -> (u64, Vec<JitterEvent>) {
    let base = budgets::BUDGET_DESERIALIZE_US / 2;
    run_phase("deserialize_verify", base, cfg).await
}

#[instrument(skip(cfg))]
async fn cost_model_schedule(cfg: &PipelineConfig) -> (u64, Vec<JitterEvent>) {
    let base = budgets::BUDGET_COST_MODEL_US / 2;
    run_phase("cost_model_schedule", base, cfg).await
}

#[instrument(skip(cfg))]
async fn execute_transactions(cfg: &PipelineConfig) -> (u64, Vec<JitterEvent>) {
    // Execute is the longest phase; base is 40 % of budget
    let base = (budgets::BUDGET_EXECUTE_US as f64 * 0.6) as u64;
    run_phase("execute_transactions", base, cfg).await
}

#[instrument(skip(cfg))]
async fn record_poh(cfg: &PipelineConfig) -> (u64, Vec<JitterEvent>) {
    let base = budgets::BUDGET_RECORD_US / 2;
    run_phase("record_poh", base, cfg).await
}

#[instrument(skip(cfg))]
async fn commit_bank(cfg: &PipelineConfig) -> (u64, Vec<JitterEvent>) {
    let base = budgets::BUDGET_COMMIT_US / 2;
    run_phase("commit_bank", base, cfg).await
}

// ── Full pipeline round ────────────────────────────────────────────────────────

/// Run one complete pipeline round and return per-phase timings.
/// This is wrapped in a span visible in tokio-console as "pipeline_round".
pub async fn run_round(cfg: &PipelineConfig) -> RoundResult {
    let round_start = Instant::now();
    let mut all_jitter = Vec::new();

    let (recv_us, mut j) = receive_ingress(cfg)
        .instrument(tracing::info_span!("phase/receive_ingress"))
        .await;
    all_jitter.append(&mut j);

    let (deser_us, mut j) = deserialize_verify(cfg)
        .instrument(tracing::info_span!("phase/deserialize_verify"))
        .await;
    all_jitter.append(&mut j);

    let (cost_us, mut j) = cost_model_schedule(cfg)
        .instrument(tracing::info_span!("phase/cost_model"))
        .await;
    all_jitter.append(&mut j);

    let (exec_us, mut j) = execute_transactions(cfg)
        .instrument(tracing::info_span!("phase/execute"))
        .await;
    all_jitter.append(&mut j);

    let (rec_us, mut j) = record_poh(cfg)
        .instrument(tracing::info_span!("phase/record_poh"))
        .await;
    all_jitter.append(&mut j);

    let (commit_us, mut j) = commit_bank(cfg)
        .instrument(tracing::info_span!("phase/commit_bank"))
        .await;
    all_jitter.append(&mut j);

    let total_us = round_start.elapsed().as_micros() as u64;

    RoundResult {
        receive_us: recv_us,
        deserialize_us: deser_us,
        cost_model_us: cost_us,
        execute_us: exec_us,
        record_us: rec_us,
        commit_us: commit_us,
        total_us,
        jitter_sources: all_jitter,
    }
}
