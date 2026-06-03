//! Votor per-round timing budgets extracted from Figure 2 / Section 2.6
//! of the Alpenglow paper (Anza, 2024).
//!
//! Figure 2 shows a timeline where t=0 is the start of a 400 ms slot:
//!
//!   Leader sends   ──────────────────►  ~175ms
//!   Relays send           ──────────►  ~100ms (overlap with leader)
//!   Notar. votes                  ──►  ──►    notarization ~200ms,
//!                                             fast-finalization ~250ms
//!   Final. votes                       ──────► slow-finalization 400ms
//!
//! The banking stage must finish its work (receive → execute → record → commit)
//! *before* the leader can begin sending shreds, which means the transaction
//! processing pipeline has roughly 175ms of the 400ms slot to complete.
//!
//! We split that 175ms budget across the six observable phases that Agave's
//! banking_stage / consume_worker already tracks:

use std::time::Duration;

// ── Top-level Votor round parameters (Figure 2) ───────────────────────────────

/// Total slot duration in Solana / Alpenglow.
pub const SLOT_DURATION_MS: u64 = 400;

/// Deadline by which the leader must finish sending shreds so relays can
/// retransmit and validators can begin voting (notarization window opens).
pub const LEADER_SEND_DEADLINE_MS: u64 = 175;

/// Notarization deadline: 2/3-stake threshold of notar-votes must be collected
/// by this time for the block to be notarized in the current slot.
pub const NOTARIZATION_DEADLINE_MS: u64 = 200;

/// Fast-finalization deadline: if 80 % of stake sends fast-finalization votes
/// before this point the block is immediately finalized without waiting for the
/// slow path.
pub const FAST_FINALIZATION_DEADLINE_MS: u64 = 250;

/// Slow-finalization deadline: full slot boundary; the block is finalized via
/// the slow path if the fast path was not reached.
pub const SLOW_FINALIZATION_DEADLINE_MS: u64 = 400;

// ── Banking-stage phase budgets (derived from Figure 2) ───────────────────────
//
// The transaction processing pipeline must complete within LEADER_SEND_DEADLINE_MS
// (175 ms) so that the leader can start transmitting shreds to relays.
// We assign each phase a share of that budget proportional to what Agave's own
// profiling data shows for a healthy validator.

/// Phase 1 — Receive and buffer ingress packets from the TPU port.
/// This is bounded by network I/O; we give it 40 ms.
pub const BUDGET_RECEIVE_US: u64 = 40_000;

/// Phase 2 — Deserialize packets into sanitized transactions and run
/// signature verification.
pub const BUDGET_DESERIALIZE_US: u64 = 15_000;

/// Phase 3 — Cost-model scheduling: assign compute-units, check block limits,
/// deconflict account locks.
pub const BUDGET_COST_MODEL_US: u64 = 10_000;

/// Phase 4 — Execute transactions through the SVM (load accounts, run BPF,
/// apply state changes).  This is the heaviest phase; 60 ms budget.
pub const BUDGET_EXECUTE_US: u64 = 60_000;

/// Phase 5 — Record to PoH (hash transactions into the ledger stream).
pub const BUDGET_RECORD_US: u64 = 30_000;

/// Phase 6 — Commit results to the bank (update account state, index txs).
pub const BUDGET_COMMIT_US: u64 = 20_000;

/// Sum of all phase budgets; must be ≤ LEADER_SEND_DEADLINE_MS * 1000.
pub const TOTAL_PIPELINE_BUDGET_US: u64 = BUDGET_RECEIVE_US
    + BUDGET_DESERIALIZE_US
    + BUDGET_COST_MODEL_US
    + BUDGET_EXECUTE_US
    + BUDGET_RECORD_US
    + BUDGET_COMMIT_US;

// ── Helper: budget as Duration ─────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub struct PhaseBudget {
    pub name: &'static str,
    pub budget_us: u64,
    /// Which Votor deadline does exceeding this phase threaten?
    pub threatens: &'static str,
}

pub fn all_budgets() -> [PhaseBudget; 6] {
    [
        PhaseBudget {
            name: "receive_ingress",
            budget_us: BUDGET_RECEIVE_US,
            threatens: "leader send window",
        },
        PhaseBudget {
            name: "deserialize_verify",
            budget_us: BUDGET_DESERIALIZE_US,
            threatens: "leader send window",
        },
        PhaseBudget {
            name: "cost_model_schedule",
            budget_us: BUDGET_COST_MODEL_US,
            threatens: "leader send window",
        },
        PhaseBudget {
            name: "execute_transactions",
            budget_us: BUDGET_EXECUTE_US,
            threatens: "leader send window + notarization",
        },
        PhaseBudget {
            name: "record_poh",
            budget_us: BUDGET_RECORD_US,
            threatens: "notarization deadline",
        },
        PhaseBudget {
            name: "commit_bank",
            budget_us: BUDGET_COMMIT_US,
            threatens: "notarization deadline",
        },
    ]
}

#[allow(dead_code)]
pub fn budget_duration(us: u64) -> Duration {
    Duration::from_micros(us)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_fits_leader_send_window() {
        assert!(
            TOTAL_PIPELINE_BUDGET_US <= LEADER_SEND_DEADLINE_MS * 1_000,
            "Pipeline budget {}us exceeds leader send window {}us",
            TOTAL_PIPELINE_BUDGET_US,
            LEADER_SEND_DEADLINE_MS * 1_000
        );
    }
}
