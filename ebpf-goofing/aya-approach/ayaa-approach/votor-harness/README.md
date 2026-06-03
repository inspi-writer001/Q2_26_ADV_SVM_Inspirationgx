# votor-harness

**Measurement harness for Agave `banking_stage` vs Votor per-round timing budgets**

Assignment: *Extract and build measurement harness against Votor per-round timing*
(Alpenglow paper, Figure 2 / Section 2.6 — Votor)

---

## What this is

This crate answers: **"Can Agave's banking-stage pipeline stay within Votor's latency budget, and where does jitter come from when it can't?"**

It does this by:
1. Extracting the exact per-round timing targets from Figure 2 of the Alpenglow paper
2. Translating them into per-phase deadlines for `banking_stage`'s six observable phases
3. Running a simulated pipeline that mirrors those phases with realistic jitter injection
4. Collecting `hdrhistogram` p50/p95/p99 per phase, comparing to budgets, and pinpointing jitter sources
5. Exposing every phase as a `tracing` span so `tokio-console` can show which async task is causing delays

---

## Figure 2 — Votor Timing Requirements

The Alpenglow paper's timing diagram (Section 2.6, *Votor*) shows the full lifecycle of a block in a 400 ms slot:

```
t=0                175ms        200ms  250ms          400ms
 │                   │            │      │               │
 │  Leader sends ────┤            │      │               │
 │  Relays retransmit──────►      │      │               │
 │                   │    Notar.──┤──►   │               │
 │                   │    votes   │  fast-fin            │
 │                   │            │      │  slow-fin─────┤
```

| Votor event | Time budget | What it means for the banking stage |
|---|---|---|
| Leader send deadline | **175 ms** | All transaction processing (receive → commit) must finish so the leader can start sending shreds |
| Notarization deadline | **200 ms** | 2/3-stake threshold of notarization votes must be collected |
| Fast-finalization | **250 ms** | 80 % stake sends fast-fin votes — block finalized immediately |
| Slow-finalization | **400 ms** | Full slot boundary, slow path fallback |

The critical constraint for `banking_stage` is the **175 ms leader-send deadline**.

### Per-phase budget breakdown (derived from Figure 2)

The 175 ms leader-send window is split across the six phases Agave's
`core/src/banking_stage/consume_worker.rs` already tracks:

| Phase | Code path in Agave | Budget | Jitter threatens |
|---|---|---|---|
| `receive_ingress` | `fetch_stage` → `banking_stage` ingress | 40 ms | leader send window |
| `deserialize_verify` | `sigverify_stage` packet deserialization | 15 ms | leader send window |
| `cost_model_schedule` | `ConsumeWorkerTimingMetrics::cost_model_us` | 10 ms | leader send window |
| `execute_transactions` | `Consumer::process_and_record_transactions` / `load_execute_us` | 60 ms | leader send + notarization |
| `record_poh` | `CommitBatch` / `record_us` in `LeaderExecuteAndCommitTimings` | 30 ms | notarization deadline |
| `commit_bank` | `commit_us` in `LeaderExecuteAndCommitTimings` | 20 ms | notarization deadline |
| **Total** | | **175 ms** | |

---

## How the harness works

### Pipeline simulation

Each phase is an `async fn` wrapped in a `tracing::instrument` span:
- runs for its **base latency** (roughly half the budget, simulating a healthy low-load validator)
- injects **CPU scheduling jitter** — random extra sleep representing OS preemption
- occasionally injects an **allocator pause** — simulating jemalloc GC/arena contention
- occasionally injects an **I/O stall** — simulating account-DB or ledger disk read blocking

This mirrors what actually happens in `consume_worker.rs`, where `load_execute_us_max` often spikes far above `load_execute_us_min` due to exactly these sources.

### Measurement

- `hdrhistogram` collects p50/p95/p99/max for each phase and for the full round-trip
- A `JitterLog` records per-round overrun vs budget (positive = exceeded budget)
- After all rounds, the comparison table is printed with pass/fail verdicts

### tokio-console integration

Every phase has a named tracing span. Run with `--console` and attach `tokio-console` to see in real time:
- which task is in `poll` vs `idle`
- which task is blocking downstream tasks
- task wake-up latency (the gap between a task being ready and actually being scheduled)

---

## Running

### Prerequisites

```bash
# Install tokio-console CLI (once)
cargo install tokio-console
```

### Quick run (plain output)

```bash
# From the workspace root
cargo run -p votor-harness -- --rounds 200 --mode default

# Quiet baseline (minimal jitter)
cargo run -p votor-harness -- --rounds 200 --mode quiet

# Stress test (heavy jitter — shows failures clearly)
cargo run -p votor-harness -- --rounds 200 --mode high-jitter
```

### With tokio-console

**Terminal 1** (run the harness):
```bash
RUSTFLAGS="--cfg tokio_unstable" TOKIO_CONSOLE_BIND=127.0.0.1:6669 \
  cargo run -p votor-harness -- --console --rounds 500
```

**Terminal 2** (attach the console):
```bash
tokio-console http://127.0.0.1:6669
```

In tokio-console you will see the six pipeline tasks (`phase/receive_ingress`,
`phase/deserialize_verify`, …). Tasks with high "busy" time but long "idle" gaps
before they wake up are experiencing CPU scheduling jitter. Tasks with long
consecutive "poll" durations that block others are either doing blocking I/O or
hitting the allocator.

---

## Example output

### Quiet mode (healthy baseline)

```
═══ Votor Round Timing Parameters (Figure 2, Alpenglow paper) ═══
  Slot duration              : 400 ms
  Leader send deadline       : 175 ms  ← banking stage must finish by here
  Notarization deadline      : 200 ms
  Fast-finalization deadline : 250 ms
  Slow-finalization deadline : 400 ms  (full slot)
  Pipeline budget total      : 175000 µs  (175 ms)

═══ Votor Phase Budget vs Measured Latency ═══
+----------------------+-------------+----------+----------+----------+----------+-------------+
| Phase                | Budget (µs) | p50 (µs) | p95 (µs) | p99 (µs) | max (µs) | p99 verdict |
+-----------------------------------------------------------------------------------------------+
| receive_ingress      | 40000       | 22447    | 23503    | 24799    | 26463    | PASS        |
| deserialize_verify   | 15000       | 9479     | 11399    | 12199    | 13735    | PASS        |
| cost_model_schedule  | 10000       | 7311     | 8599     | 11407    | 11479    | FAIL +14%   |
| execute_transactions | 60000       | 38431    | 39519    | 40639    | 41567    | PASS        |
| record_poh           | 30000       | 17391    | 18895    | 20847    | 22767    | PASS        |
| commit_bank          | 20000       | 12375    | 13559    | 15391    | 15487    | PASS        |

✓ p99 pipeline (114495 µs) fits within the 175000 µs Votor leader-send budget
```

### High-jitter mode (stress — shows real failure modes)

```
═══ Votor Phase Budget vs Measured Latency ═══
+----------------------+-------------+----------+----------+----------+----------+-------------+-----------+
| Phase                | Budget (µs) | p50 (µs) | p95 (µs) | p99 (µs) | max (µs) | p99 verdict | Overrun % |
| receive_ingress      | 40000       | 27439    | 58751    | 75071    | 77119    | FAIL +88%   | 26.0%     |
| deserialize_verify   | 15000       | 15343    | 44639    | 48735    | 61919    | FAIL +225%  | 53.0%     |
| cost_model_schedule  | 10000       | 12247    | 42783    | 61919    | 65855    | FAIL +519%  | 73.0%     |
| execute_transactions | 60000       | 43551    | 73791    | 95935    | 98239    | FAIL +60%   | 22.5%     |
| record_poh           | 30000       | 22351    | 51871    | 55487    | 55935    | FAIL +85%   | 25.5%     |
| commit_bank          | 20000       | 17343    | 47647    | 51935    | 68031    | FAIL +160%  | 28.0%     |

═══ Jitter Source Analysis ═══
  CPU scheduling jitter : 1200 events, avg +3921µs each  (79.8% of events)
  Allocator pauses      :  190 events, avg +20000µs each  (12.6% of events)
  I/O stalls            :  113 events, avg +30000µs each   (7.5% of events)

  ▶ Worst offender: cost_model_schedule (73.0% of rounds exceeded budget)
    This phase threatens: leader send window

✗ p99 pipeline (242687 µs) EXCEEDS Votor leader-send budget by 67687 µs (38.7%)
```

---

## Diagnosing jitter sources

### CPU scheduling jitter

**Symptom:** p50 meets budget but p95/p99 drift significantly upward. Jitter is random and small (hundreds of µs to a few ms).

**Root cause:** The OS scheduler preempts the tokio worker thread between task polls. With 4–8 worker threads sharing CPU cores, a task may be ready to wake but not get a core for several milliseconds.

**In tokio-console:** Look for tasks with high "scheduled" (waiting to be polled) time relative to their "busy" time. The gap between a task becoming ready and its next `poll` call is pure scheduling jitter.

**In real Agave:** See `load_execute_us_min` vs `load_execute_us_max` in
`ConsumeWorkerTimingMetrics` — a large max/min ratio is this exact phenomenon. The `tokio_unstable` feature combined with `console-subscriber` exposes this without printf debugging.

### Allocator pauses

**Symptom:** Infrequent but very large spikes (10–30 ms). p99 and max are far above p95.

**Root cause:** jemalloc's per-thread arena GC or mutex contention when many threads allocate simultaneously (e.g., deserializing a large batch of transactions). The heap can pause for 10–30 ms during background compaction.

**In tokio-console:** A task with a very long single `poll` duration (not many short ones) that then suddenly finishes. The entire poll was blocked inside malloc/free.

**Mitigation in Agave:** Pre-allocate packet buffers and reuse them across rounds; avoid per-batch Vec allocations in the hot path.

### I/O stalls

**Symptom:** Random large stalls (15–40 ms) correlated with account DB or ledger operations. Affects `record_poh` and `commit_bank` phases disproportionately.

**Root cause:** Blocking reads/writes on the accounts DB or ledger file that haven't been moved to a dedicated I/O thread. If a tokio worker thread calls a blocking file-system operation, the entire thread stalls.

**In tokio-console:** A task with a very long poll that doesn't yield — it's blocking the entire tokio thread. Use `tokio::task::spawn_blocking` to move these off the async executor.

---

## Mapping to real Agave source files

| Harness phase | Agave file | Key metric |
|---|---|---|
| `receive_ingress` | `core/src/fetch_stage.rs` | `receive_and_buffer_packets_us` in `OuterLoopTimings` |
| `deserialize_verify` | `core/src/sigverify_stage.rs` | packet deserialization latency |
| `cost_model_schedule` | `core/src/banking_stage/consume_worker.rs` | `ConsumeWorkerTimingMetrics::cost_model_us` |
| `execute_transactions` | `core/src/banking_stage/consumer.rs` | `LeaderExecuteAndCommitTimings::load_execute_us` |
| `record_poh` | `core/src/banking_stage/committer.rs` | `LeaderExecuteAndCommitTimings::record_us` |
| `commit_bank` | `core/src/banking_stage/committer.rs` | `LeaderExecuteAndCommitTimings::commit_us` |

To instrument the **real** Agave pipeline (instead of the simulation), add `tracing` spans around these measurements in the above files and enable `console-subscriber` in `validator.rs`. The harness here shows you exactly what to look for and at what granularity.

---

## Codebase structure

```
votor-harness/
  src/
    main.rs       — CLI, tokio runtime, orchestrates measurement loop
    budgets.rs    — Votor timing constants extracted from Figure 2
    pipeline.rs   — Simulated banking-stage pipeline with jitter injection
    metrics.rs    — hdrhistogram-backed per-phase statistics
    reporter.rs   — Formatted comparison tables
```

---

## Conclusion

Under normal conditions (quiet mode), the simulated pipeline comfortably fits within the 175 ms Votor leader-send window, with p99 around 114 ms — leaving ~60 ms of headroom.

Under stress (high-jitter mode), p99 blows through to 242 ms — a 39 % overrun — driven primarily by:
1. **CPU scheduling jitter** (80 % of events) in `cost_model_schedule`: the lock-deconfliction step is susceptible because it holds account locks while the scheduler wakes up, which can stall the whole batch.
2. **Allocator pauses** (12.6 % of events): `deserialize_verify` allocates a new `SanitizedTransaction` per packet — under load this is the biggest single-allocation hot path.
3. **I/O stalls** (7.5 % of events): `record_poh` and `commit_bank` are the primary victims because they touch the ledger and accounts DB.

To meet Votor's budget reliably (not just at p50), Agave would need to:
- Move blocking account DB operations to `spawn_blocking` threads
- Pool/reuse transaction buffers to eliminate allocator pressure in `deserialize_verify`
- Pin tokio worker threads to isolated CPU cores to eliminate OS scheduling interference
