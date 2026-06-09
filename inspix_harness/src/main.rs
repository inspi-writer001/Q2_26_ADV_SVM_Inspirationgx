use solana_ledger::genesis_utils::{
    GenesisConfigInfo, bootstrap_validator_stake_lamports, create_genesis_config_with_leader,
};

use crate::{
    measure_banking_stage::measure_banking_stage_slot,
    measure_pre_phahse_slot_timing::measure_pre_phase_slot_timing,
};
use colored::*;

mod budget;
mod measure_banking_stage;
mod measure_pre_phahse_slot_timing;
#[tokio::main]
async fn main() {
    println!("Hello, world!");
    console_subscriber::init();
    eprintln!(
        "{}",
        "tokio-console subscriber active — connect with: tokio-console http://127.0.0.1:6669"
            .cyan()
    );

    print_votor_parameters().await;
}

pub async fn print_votor_parameters() {
    use crate::budget::*;
    println!(
        "\n{}",
        "═══ Votor Round Timing Parameters (Highlighted in Alpenglow paper) ═══".bold()
    );
    println!("  Slot duration              : {} ms", SLOT_DURATION_MS);

    println!(
        "  Slow-finalization deadline : {} ms  (full slot)",
        SLOW_FINALIZATION_DEADLINE_MS
    );

    println!();
    measure_banking_stage_slot().await;
    println!();
    measure_pre_phase_slot_timing();
}

fn create_slow_genesis_config(lamports: u64) -> GenesisConfigInfo {
    let validator_pubkey = solana_pubkey::new_rand();
    let mut info = create_genesis_config_with_leader(
        lamports,
        &validator_pubkey,
        bootstrap_validator_stake_lamports(),
    );
    // Extend ticks so the slot doesn't expire across N iterations.
    info.genesis_config.ticks_per_slot *= 1024;
    info
}

// Number of consecutive slot executions to measure; jitter = max − min.
const NUMBER_OF_ITERATIONS: usize = 20;
