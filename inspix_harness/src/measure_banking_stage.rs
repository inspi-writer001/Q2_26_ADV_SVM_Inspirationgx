use core::{num::NonZeroUsize, sync::atomic::Ordering, time::Duration};
use std::sync::Arc;

use agave_banking_stage_ingress_types::BankingPacketBatch;
use colored::*;
use crossbeam_channel::unbounded;
use solana_core::{
    banking_stage::{
        BankingStage, committer::Committer, consumer::Consumer,
        transaction_scheduler::scheduler_controller::SchedulerConfig,
    },
    banking_trace::{BankingTracer, Channels},
    validator::{BlockProductionMethod, SchedulerPacing},
};
use solana_entry::entry_or_marker::EntryOrMarker;
use solana_ledger::{
    blockstore::Blockstore,
    genesis_utils::{
        GenesisConfigInfo, bootstrap_validator_stake_lamports, create_genesis_config_with_leader,
    },
    get_tmp_ledger_path_auto_delete,
};
use solana_perf::packet::to_packet_batches;
use solana_poh::{
    poh_recorder::create_test_recorder, record_channels::record_channels,
    transaction_recorder::TransactionRecorder,
};
use solana_runtime::bank::Bank;
use tokio::{
    sync::mpsc,
    time::{Instant, sleep},
};
use tracing::Instrument;

use crate::{
    NUMBER_OF_ITERATIONS,
    budget::{VOTOR_DELTA_BLOCK_MS, VOTOR_DELTA_MS, return_statistics},
    create_slow_genesis_config,
};

pub async fn measure_banking_stage_slot() {
    // agave_logger::setup();

    let GenesisConfigInfo {
        genesis_config,
        mint_keypair,
        ..
    } = create_slow_genesis_config(1_000_000_000);

    let (bank, bank_forks) = Bank::new_for_tests(&genesis_config).wrap_with_bank_forks_for_tests();
    let start_hash = bank.last_blockhash();

    let banking_tracer = BankingTracer::new_disabled();
    let Channels {
        non_vote_sender,
        non_vote_receiver,
        tpu_vote_sender,
        tpu_vote_receiver,
        gossip_vote_sender,
        gossip_vote_receiver,
    } = banking_tracer.create_channels();

    let ledger_path = get_tmp_ledger_path_auto_delete!();
    let blockstore =
        Arc::new(Blockstore::open(ledger_path.path()).expect("failed to create blockstore"));

    let (exit, poh_recorder, _poh_controller, transaction_recorder, poh_service, entry_receiver) =
        create_test_recorder(bank, blockstore, None, None);

    let (replay_vote_sender, _replay_vote_receiver) = unbounded();

    let banking_stage = BankingStage::new_num_threads(
        BlockProductionMethod::CentralSchedulerGreedy,
        poh_recorder.clone(),
        transaction_recorder,
        non_vote_receiver,
        tpu_vote_receiver,
        gossip_vote_receiver,
        mpsc::channel(1).1,
        NonZeroUsize::new(4).unwrap(),
        SchedulerConfig {
            scheduler_pacing: SchedulerPacing::Disabled,
        },
        None,
        replay_vote_sender,
        None,
        bank_forks,
        None,
        Arc::default(),
    );

    // N iterations through the same banking stage
    // Each iteration sends one transfer to a fresh recipient and records
    // how long until the committed entry arrives.  The slot stays open
    // because ticks_per_slot was multiplied by 1024.
    let mut latencies_ms: Vec<u64> = Vec::with_capacity(NUMBER_OF_ITERATIONS);

    for i in 0..NUMBER_OF_ITERATIONS {
        // building a transfer transaction to transfer lamports to a recipient
        let recipient = solana_pubkey::new_rand();
        let tx = solana_system_transaction::transfer(&mint_keypair, &recipient, 1, start_hash);
        let batches = to_packet_batches(&[tx], 1);

        let t0 = Instant::now();

        non_vote_sender
            .send(BankingPacketBatch::new(batches))
            .unwrap();

        // Run the wait-for-commit poll as its own named tokio task so
        // tokio-console can show it as a distinct task: its busy/idle
        // split (poll vs. await sleep) is exactly the signal that tells
        // you whether latency comes from scheduling delay (task waiting
        // to be polled) or from the work itself (poll taking too long).
        let receiver = entry_receiver.clone();
        let elapsed_ms = tokio::spawn(
            async move {
                loop {
                    if let Ok((_bank, (EntryOrMarker::Entry(entry), _))) = receiver.try_recv() {
                        // checking the receiver channel i.e  looking for evidence that our specific input transaction made it all the way through and got committed., i.e. poll the BankingStage's output (committed entries) to detect when our transaction has made it all the way through
                        if !entry.transactions.is_empty() {
                            break t0.elapsed().as_millis() as u64;
                        }
                    }
                    sleep(Duration::from_millis(1)).await;
                }
            }
            .instrument(tracing::info_span!("wait_for_commit", iter = i)),
        )
        .await
        .unwrap();

        println!("[iter {:>2}] send to commit: {:>4} ms", i, elapsed_ms);
        latencies_ms.push(elapsed_ms);
    }

    let delta_timeout = 3 * VOTOR_DELTA_MS;
    let timeout = delta_timeout + VOTOR_DELTA_BLOCK_MS;

    // Teardown
    drop(non_vote_sender);
    drop(tpu_vote_sender);
    drop(gossip_vote_sender);
    banking_stage.join().unwrap();

    exit.store(true, Ordering::Relaxed);
    poh_service.join().unwrap();
    drop(poh_recorder);

    for (_bank, (eom, _)) in entry_receiver.iter() {
        let _ = eom.unwrap_entry();
    }

    // Report
    let (min, mean, max) = return_statistics(&latencies_ms);
    let jitter = max - min;
    println!("\nBanking Jitter Report ({NUMBER_OF_ITERATIONS} runs)\n");

    println!("from send to committed entry (ms):");
    println!("  min {min}  mean {mean}  max {max}  jitter {jitter}\n");

    println!("Votor timeout: {}", timeout);
    println!("Votor budget (Delta_block = {VOTOR_DELTA_BLOCK_MS} ms):");
    println!(
        "  mean: {}",
        if mean <= VOTOR_DELTA_BLOCK_MS {
            "PASS"
        } else {
            "OVER"
        }
    );
    println!(
        "  max:  {}",
        if max <= VOTOR_DELTA_BLOCK_MS {
            "PASS"
        } else {
            "OVER"
        }
    );

    assert_eq!(latencies_ms.len(), NUMBER_OF_ITERATIONS);
    // assert!(latencies_ms.iter().all(|&ms| ms > 0));
}
