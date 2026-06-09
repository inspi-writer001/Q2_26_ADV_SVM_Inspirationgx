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

// ── Top-level Votor round parameters (Figure 2) ───────────────────────────────

/// Total slot duration in Solana / Alpenglow.
pub const SLOT_DURATION_MS: u64 = 400;

/// Fast-finalization deadline: if 80 % of stake sends fast-finalization votes
/// before this point the block is immediately finalized without waiting for the
/// slow path.
pub const FAST_FINALIZATION_DEADLINE_MS: u64 = 250;

/// Slow-finalization deadline: full slot boundary; the block is finalized via
/// the slow path if the fast path was not reached.
pub const SLOW_FINALIZATION_DEADLINE_MS: u64 = 400;

// Votor per-round timing from Alpenglow Figure 2
// Timeout(i) = clock() + delta_timeout + (i − s + 1) · delta_block
// Finalization: 1 round ≥ 80% stake OR 2 rounds ≥ 60% stake.
pub const VOTOR_DELTA_BLOCK_MS: u64 = 400;
pub const VOTOR_DELTA_MS: u64 = 50; // assuming 50ms

pub fn return_statistics(vals: &[u64]) -> (u64, u64, u64) {
    let min = *vals.iter().min().unwrap_or(&0);
    let max = *vals.iter().max().unwrap_or(&0);
    let mean = if vals.is_empty() {
        0
    } else {
        vals.iter().sum::<u64>() / vals.len() as u64
    };
    (min, mean, max)
}
