# Measuring Votor Component in Agave's repo

A huge sum of this work was inspired by JK from his [repo](https://github.com/jkrishnad/banking-jitter-harness/tree/main) here, it took a while trying to wrap my head around it, but looks like I finally got it, s/o to JK.

## What this is?

### Instructions:

**_Read Figure 2 of the Alpenglow [paper](https://www.anza.xyz/alpenglow-1-1), extract the actual per-round timing
requirements Votor specifies, then build a measurement harness against
those exact numbers using Agave's existing `core/src/banking_stage.rs`
as the real system under observation._**

_Test was done on commit: fed083ba3fb0ac5f0fb5ec93a9c98eff8cf32ee6 https://github.com/anza-xyz/agave/blob/master/core/src/banking_stage.rs_

### Running this project

```bash
RUSTFLAGS="--cfg tokio_unstable" cargo run
```

### What this harness covers

- Measures how long it takes for a non_vote message to get into the leader validator on coldstart [first tx to the leader] and other rounds [consequent transactions]
- Measures the per-phase breakdown inside the `Consumer`'s `process_and_record_transactions` path (bypassing the full BankingStage pipeline) — capturing `load_execute`, `freeze_lock`, `record`, and `commit` latencies in microseconds across N iterations, with min/mean/max/jitter for each phase

### Background Study

- **Tick**: A Tick is a PoH [Proof of History]'s basic unit of elapsed time - a fixed number of sequential SHA256 hashes that prove "real time passed" without needing a wall clock. Default tick is **64 ticks per slot**, where **1 slot = 400ms**, so each tick will roughly be **6.25ms**.

`create_slow_genesis_config` multiplies `ticks_per_slot` by 1024 (main.rs:54) - this increases the number of ticks required to close a slot (64 × 1024 = 65,536 ticks/slot), not the duration of each individual tick. The slot therefore lasts 1024× longer: 400ms × 1024 = **409,600ms ≈ 410 sec ≈ 6.8 min** — we do this so the bank doesn't expire across N iterations of the harness.

- **Bank**: The Bank represents the state of accounts per slot/block. [ there can be two states here - state of accounts before execution, state of accounts after execution ]. The Bank module coordinates all transaction `ingestion`, `commitment` and `execution`.

- **BankForks**: manages the DAG of all Banks currently being tracked (the fork tree), tracking which Bank is the root and which are still "working". BankingStage needs it to know which bank is the current leader slot's bank. `BankForks` is the validator's live map of all candidate ledger states that haven't been finalized yet. It is a tree data structure where each node is a Bank.

- **DAG**: Directed Acyclic Graph — a set of nodes connected by one-directional edges with no cycles (you can never follow the arrows back to where you started).

In `BankForks`, each node is a Bank (a snapshot of ledger state at one slot), and each edge points from a parent bank → child bank. It's "directed" because the relationship only goes one way (a child knows its parent, time only moves forward), and "acyclic" because a bank can never be its own ancestor - the chain of slots only extends forward.

`BankForks` keeps track of all these live branches simultaneously:

`the root` — the oldest bank that's been finalized/rooted (old forks below it get pruned away, since consensus has settled there permanently)
`the working banks` — the newer banks at the tips of the still-competing branches, where new transactions are actively being processed.

```rust
let banking_tracer = BankingTracer::new_disabled();
let Channels { non_vote_sender, non_vote_receiver, tpu_vote_sender, tpu_vote_receiver, gossip_vote_sender, gossip_vote_receiver } = banking_tracer.create_channels();
```

`BankingTracer` is normally what records every packet batch to disk for debugging; `new_disabled()` gives us the channel plumbing without the tracing overhead. Three channel pairs feed the BankingStage, mirroring how the real TPU pipeline splits traffic: non_vote = ordinary user transactions (this is the one the harness sends transfers through), tpu_vote = this validator's own votes, gossip_vote = votes relayed from peers.

## Harness data from run

```text
═══ Votor Round Timing Parameters (Highlighted in Alpenglow paper) ═══
  Slot duration              : 400 ms
  Slow-finalization deadline : 400 ms  (full slot)

[iter  0] send to commit:   66 ms
[iter  1] send to commit:    2 ms
[iter  2] send to commit:    3 ms
[iter  3] send to commit:    2 ms
[iter  4] send to commit:    2 ms
[iter  5] send to commit:    2 ms
[iter  6] send to commit:    5 ms
[iter  7] send to commit:    4 ms
[iter  8] send to commit:    2 ms
[iter  9] send to commit:    4 ms
[iter 10] send to commit:    2 ms
[iter 11] send to commit:    2 ms
[iter 12] send to commit:    2 ms
[iter 13] send to commit:    2 ms
[iter 14] send to commit:    2 ms
[iter 15] send to commit:    1 ms
[iter 16] send to commit:    2 ms
[iter 17] send to commit:    2 ms
[iter 18] send to commit:    2 ms
[iter 19] send to commit:    4 ms

Banking Jitter Report (20 runs)

from send to committed entry (ms):
  min 1  mean 5  max 66  jitter 65

Votor timeout: 550
Votor budget (Delta_block = 400 ms):
  mean: PASS
  max:  PASS
```

and on slot phase timing

```text
[iter  0]  load_execute=   144µs  freeze_lock=     0µs  record=    17µs  commit=    55µs
[iter  1]  load_execute=    95µs  freeze_lock=     0µs  record=    12µs  commit=    71µs
[iter  2]  load_execute=   102µs  freeze_lock=     0µs  record=    12µs  commit=    37µs
[iter  3]  load_execute=    84µs  freeze_lock=     0µs  record=    10µs  commit=    36µs
[iter  4]  load_execute=    90µs  freeze_lock=     0µs  record=    11µs  commit=    34µs
[iter  5]  load_execute=    84µs  freeze_lock=     0µs  record=    10µs  commit=    32µs
[iter  6]  load_execute=    83µs  freeze_lock=     0µs  record=    10µs  commit=    32µs
[iter  7]  load_execute=    82µs  freeze_lock=     0µs  record=    10µs  commit=    35µs
[iter  8]  load_execute=    85µs  freeze_lock=     0µs  record=    10µs  commit=    35µs
[iter  9]  load_execute=    82µs  freeze_lock=     0µs  record=    10µs  commit=    35µs
[iter 10]  load_execute=    84µs  freeze_lock=     0µs  record=    13µs  commit=    36µs
[iter 11]  load_execute=    83µs  freeze_lock=     0µs  record=    16µs  commit=    36µs
[iter 12]  load_execute=    82µs  freeze_lock=     0µs  record=    10µs  commit=    32µs
[iter 13]  load_execute=    82µs  freeze_lock=     0µs  record=    10µs  commit=    35µs
[iter 14]  load_execute=    82µs  freeze_lock=     0µs  record=    10µs  commit=    41µs
[iter 15]  load_execute=    89µs  freeze_lock=     0µs  record=    11µs  commit=    33µs
[iter 16]  load_execute=    84µs  freeze_lock=     0µs  record=    10µs  commit=    37µs
[iter 17]  load_execute=    87µs  freeze_lock=     0µs  record=    11µs  commit=    36µs
[iter 18]  load_execute=    94µs  freeze_lock=     0µs  record=    11µs  commit=    36µs
[iter 19]  load_execute=    86µs  freeze_lock=     0µs  record=    11µs  commit=    32µs

LeaderExecuteAndCommitTimings — 20 runs (µs):
  phase         min    mean     max  jitter
  load_execute      82      89     144      62
  freeze_lock        0       0       0       0
  record            10      11      17       7
  commit            32      37      71      39

```

## Conclusions:

From observing the system we can see that the cause for jitter was thread/scheduler initialization on first use — it only happens on iter 0 (coldstart), where the 66 ms spike comes from BankingStage spinning up its worker threads and the OS scheduling them for the first time. All subsequent iterations settle to 1–5 ms, confirming that the execution path itself is stable once warm.

Key takeaways:

- **Coldstart is the sole source of macro-level jitter**: Remove iter 0 and the jitter collapses from 65 ms to ~4 ms (5 ms max – 1 ms min). Real validators do not face this cost: BankingStage is warm before the leader window opens, so this spike is a harness artifact rather than a production concern.

- **Steady-state is well within the Votor budget**: At 1–5 ms end-to-end, a non-vote transaction clears BankingStage with well over 170 ms to spare against the tighter **~175 ms pre-shred deadline** (the window before the leader must begin sending shreds, per `budget.rs`). It also passes the full 400 ms `Delta_block` slow-finalization deadline by the same margin.

- **At the Consumer level, `commit` is the dominant source of per-phase jitter**: `load_execute` is the largest single phase (~89 µs mean) but its jitter is bounded (62 µs). `commit` has the highest _relative_ variability — 39 µs jitter on a 37 µs mean — meaning it occasionally doubles. `record` is fast and stable (~11 µs mean, 7 µs jitter), so PoH recording is not the bottleneck.

- **`freeze_lock` = 0 throughout**: In this single-transaction-at-a-time harness there is never contention on the bank freeze lock. A multi-threaded load test would be needed to observe real `freeze_lock` pressure, which could become meaningful under high-throughput conditions.

- **Total Consumer-side budget consumed**: ~137 µs mean per transaction (~0.034 % of the 400 ms slot, ~0.078 % of the 175 ms pre-shred window), confirming that BankingStage is not the bottleneck for Votor's timing requirements under this single-transaction workload.

- **`VOTOR_DELTA_MS` is an assumed value**: The 550 ms Votor timeout shown in the output is computed as `3 × Δ + Delta_block = 3 × 50 + 400`. The 50 ms Δ is an assumption in `budget.rs` (`// assuming 50ms`), not a value extracted from the Alpenglow paper — the paper treats Δ as a deployment-configurable parameter.
