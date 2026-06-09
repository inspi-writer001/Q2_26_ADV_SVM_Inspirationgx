use crossbeam_channel::unbounded;
use solana_core::banking_stage::{committer::Committer, consumer::Consumer};
use solana_ledger::genesis_utils::GenesisConfigInfo;
use solana_poh::{record_channels::record_channels, transaction_recorder::TransactionRecorder};
use solana_runtime::bank::Bank;
use solana_runtime_transaction::runtime_transaction::RuntimeTransaction;
use solana_transaction::{Transaction, sanitized::SanitizedTransaction};

use crate::{NUMBER_OF_ITERATIONS, budget::return_statistics, create_slow_genesis_config};

pub fn measure_pre_phase_slot_timing() {
    // create Genesis block config and fund validator
    let GenesisConfigInfo {
        genesis_config,
        mint_keypair,
        ..
    } = create_slow_genesis_config(1_000_000_000);

    // create the bank and transaction recorder
    let (bank, _forks) = Bank::new_with_bank_forks_for_tests(&genesis_config);

    let (record_sender, mut record_receiver) = record_channels(false);

    let recorder = TransactionRecorder::new(record_sender);
    record_receiver.restart(bank.bank_id());

    // create the replay vote sender and committer
    let (replay_vote_sender, _) = unbounded();
    let committer = Committer::new(None, replay_vote_sender, None);

    // create the consumer
    let consumer = Consumer::new(committer, recorder, None);

    let mut load_exec_all = Vec::with_capacity(NUMBER_OF_ITERATIONS);
    let mut freeze_all = Vec::with_capacity(NUMBER_OF_ITERATIONS);
    let mut record_all = Vec::with_capacity(NUMBER_OF_ITERATIONS);
    let mut commit_all = Vec::with_capacity(NUMBER_OF_ITERATIONS);

    for i in 0..NUMBER_OF_ITERATIONS {
        let start_hash = bank.last_blockhash();
        let recipient = solana_pubkey::new_rand();
        let tx = solana_system_transaction::transfer(&mint_keypair, &recipient, 1, start_hash);
        let txs = sanitize_transactions(vec![tx]);
        let output = consumer.process_and_record_transactions(&bank, &txs);

        let t = &output
            .execute_and_commit_transactions_output
            .execute_and_commit_timings;

        println!(
            "[iter {:>2}]  load_execute={:>6}µs  freeze_lock={:>6}µs  record={:>6}µs  \
                 commit={:>6}µs",
            i, t.load_execute_us, t.freeze_lock_us, t.record_us, t.commit_us,
        );

        load_exec_all.push(t.load_execute_us);
        freeze_all.push(t.freeze_lock_us);
        record_all.push(t.record_us);
        commit_all.push(t.commit_us);
    }

    println!("\nLeaderExecuteAndCommitTimings — {NUMBER_OF_ITERATIONS} runs (µs):");
    println!("  phase         min    mean     max  jitter");
    for (name, vals) in [
        ("load_execute", &load_exec_all),
        ("freeze_lock ", &freeze_all),
        ("record      ", &record_all),
        ("commit      ", &commit_all),
    ] {
        let (min, mean, max) = return_statistics(vals);
        println!(
            "  {name}  {:>6}  {:>6}  {:>6}  {:>6}",
            min,
            mean,
            max,
            max.saturating_sub(min)
        );
    }
}

// sanitize_transactions is pub(crate) in agave's test module — not importable externally.
pub fn sanitize_transactions(
    txs: Vec<Transaction>,
) -> Vec<RuntimeTransaction<SanitizedTransaction>> {
    txs.into_iter()
        .map(RuntimeTransaction::from_transaction_for_tests)
        .collect()
}
