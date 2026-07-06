# time-shredr

`time-shredr` is an Aya eBPF PoH monitor for a local Solana/Agave validator.

It attaches **uprobes** to PoH-related Rust functions inside
`solana-test-validator`, emits structured probe events from eBPF to userspace,
aggregates them into slot/tick/record-cycle metrics, and serves a local browser
dashboard.

The dashboard answers questions like:

- Is the validator clock ticking at the expected cadence?
- How many ticks are happening per slot?
- When does a transaction batch reach the PoH recorder?
- When is that batch actually mixed into the PoH chain?
- How many ticks tend to happen between record cycles?

## Why this exists

The original question was not “how do I benchmark Solana?” It was:

> Can I watch PoH happen live and explain the validator clock visually?

The answer is **yes**, with eBPF.

Aya + eBPF is the right direction because it lets us:

- attach to a running validator process without modifying validator code
- stream events out of the kernel into userspace
- build a live visualization on top of those events

## What PoH model this monitor uses

This project is built around the actual Agave PoH split:

- `solana_entry::poh::Poh`
  - the pure PoH state machine
  - `hash`, `record`, `record_batches`, `tick`
- `solana_poh::poh_recorder::PohRecorder`
  - higher-level recorder logic around the PoH state machine
- `solana_poh::poh_service::PohService`
  - the ticking/hashing service loop

The key mental model:

- A validator is continuously advancing the PoH clock.
- `tick` is the visible ledger checkpoint.
- a transaction batch gets condensed into a Merkle-root-like mixin
- that mixin is recorded into the PoH chain
- slots are made of `64` ticks by default

Defaults relevant to the dashboard:

- `DEFAULT_TICKS_PER_SECOND = 160`
- `1 tick ~= 6.25ms`
- `DEFAULT_TICKS_PER_SLOT = 64`
- `1 slot ~= 400ms`

## Research path that led to the current hooks

The project did not start by randomly attaching to a function. The path was:

1. Understand whether PoH should be traced with eBPF or benchmarked with criterion.
   - Conclusion: **eBPF**

2. Read Agave PoH-related source:
   - `../../agave/entry/src/poh.rs`
   - `../../agave/poh/src/poh_service.rs`
   - `../../agave/poh/src/poh_recorder.rs`
   - `../../agave/poh/src/record_channels.rs`
   - `../../agave/entry/src/entry.rs`

3. Confirm the conceptual events worth observing:
   - `Poh::tick`
   - `PohRecorder::record`
   - `Poh::record_batches`

4. Build a real local validator binary and inspect its symbols.
   - The source-level function names are not enough for Rust uprobes.
   - We needed the final ELF symbol names.

5. Confirm that `solana-test-validator` is a valid runtime target.
   - `program-test` uses `PohConfig::new_sleep(...)` and is not suitable for
     observing the real hashing/ticking path
   - `solana-test-validator` runs the real validator path and exposes the PoH
     symbols we need

## Why `solana-test-validator` and not `program-test`

This distinction matters.

Use `solana-test-validator` when you want a real validator process with PoH.

Do **not** use `program-test` for this monitor because it uses sleep-based PoH
configuration in test contexts (`PohConfig::new_sleep(...)`), which is not the
same thing as observing a live validator PoH loop.

`solana-test-validator` is enough for this monitor because:

- it is a real process
- it runs locally
- it produces real PoH ticks
- it produces its own internal transactions
- you can also send your own transactions into it

## Probe type and hook points

This project uses **uprobes**.

That means:

- we are attaching to userspace functions in a running executable
- not kernel kprobes
- not tracepoints
- not XDP

The target binary is:

```text
/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator
```

Current probe set:

1. `solana_entry::poh::Poh::tick`
   - meaning: the validator clock advanced one tick

2. `solana_poh::poh_recorder::PohRecorder::record`
   - meaning: a transaction batch reached the recorder layer

3. `solana_entry::poh::Poh::record_batches`
   - meaning: the batch mixin was actually committed into the PoH chain

These are “the same event” at different layers:

- `PohRecorder::record` = recorder-layer entry
- `Poh::record_batches` = actual PoH-layer mixin commit

That is why in the dashboard they tend to appear back-to-back.

## Demangled names vs mangled ELF symbol names

This was one of the first practical hurdles.

Rust function names in source are **not** the strings Aya should necessarily
use when attaching uprobes.

For example:

- demangled name:
  - `solana_entry::poh::Poh::tick`
- actual symbol in the ELF:
  - `_ZN12solana_entry3poh3Poh4tick17hdef92ea2f92866ecE`

For this project, Aya attaches using the **mangled ELF symbol name**.

### How the symbol names were found

Use `nm -C` for a demangled view:

```bash
nm -C /home/inspiration-gx/Documents/agave/target/debug/solana-test-validator | rg 'Poh::tick|PohRecorder::record|Poh::record_batches'
```

Then use plain `nm` for the actual attachable symbol names:

```bash
nm /home/inspiration-gx/Documents/agave/target/debug/solana-test-validator | rg '_ZN12solana_entry3poh3Poh4tick|_ZN10solana_poh12poh_recorder11PohRecorder6record|_ZN12solana_entry3poh3Poh14record_batches'
```

Current symbol mapping:

```text
solana_entry::poh::Poh::tick
  -> _ZN12solana_entry3poh3Poh4tick17hdef92ea2f92866ecE

solana_poh::poh_recorder::PohRecorder::record
  -> _ZN10solana_poh12poh_recorder11PohRecorder6record17h034c4c0f2780a012E

solana_entry::poh::Poh::record_batches
  -> _ZN12solana_entry3poh3Poh14record_batches17hedd65e8e61472832E
```

Important:

- those hashes are build-specific
- if the target binary changes materially, re-check the symbols

## Aya template choices used to scaffold this

This project started from the Aya template:

```bash
cargo generate https://github.com/aya-rs/aya-template
```

The important prompt answers were:

- type of eBPF program:
  - `uprobe`
- target to attach the `(u|uret)probe`:
  - `/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator`

After scaffolding, the generated code was edited manually because:

- the template starts with a single probe
- this project needs multiple PoH-specific probes
- the generated function name was replaced with the real mangled symbol names

## Project layout

This is a standard Aya split workspace:

- [`time-shredr-ebpf/`](time-shredr-ebpf)
  - eBPF programs
  - probe hooks
  - perf-event output

- [`time-shredr-common/`](time-shredr-common)
  - shared event schema
  - constants used by both sides

- [`time-shredr/`](time-shredr)
  - userspace loader
  - perf-event reader
  - event aggregator
  - local HTTP dashboard server

## What each crate does

### `time-shredr-ebpf`

Emits a compact `PohEvent` into a `PerfEventArray` for each observed probe hit.

Each event currently contains:

- kernel timestamp in ns
- pid
- tgid
- cpu
- event kind

### `time-shredr-common`

Defines:

- `PohEvent`
- event kind constants
- UI/aggregation limits
- `TICKS_PER_SLOT = 64`

### `time-shredr`

Does four things:

1. loads the eBPF object
2. attaches all three uprobes
3. reads perf events from all online CPUs
4. aggregates them into a browser dashboard model

Derived concepts in userspace:

- total ticks
- total recorder records
- total batch commits
- record cycles
- current slot progress
- observed tick cadence
- observed slot duration
- recent tick field
- recent event feed
- ticks between record cycles

## Dashboard model

The dashboard is intentionally not just a raw log dump.

It maps the three probe events into a PoH story:

- `tick`
  - heartbeat
- `recorder_record`
  - work arrived
- `record_batches`
  - mixin committed

From that it derives:

- tick cadence in ms and ticks/sec
- slot duration
- slot progress `x / 64`
- average ticks between record cycles
- recent slot summaries
- recent record-cycle graph

The “Recent ticks” grid is one dot per tick.

Every 64th tick gets a strong boundary ring so slot structure is visible without
reading text first.

## Runtime prerequisites

1. stable Rust:

```bash
rustup toolchain install stable
```

2. nightly Rust with `rust-src` for eBPF:

```bash
rustup toolchain install nightly --component rust-src
```

3. `bpf-linker`:

```bash
cargo install bpf-linker
```

4. a locally built Agave validator binary:

```bash
cd /home/inspiration-gx/Documents/agave
cargo build -p solana-test-validator
```

5. root / sufficient BPF privileges when running the monitor

## Build

From this workspace:

```bash
cd /home/inspiration-gx/Documents/adv-svm-work/ebpf-goofing/time-shredr
cargo build
```

That builds:

- the userspace monitor
- the shared crate
- the eBPF object via the build script

## Run a local validator

Start the local debug validator:

```bash
/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator --reset
```

Or if you want to keep ledger state:

```bash
/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator
```

## Run the monitor

In another terminal:

```bash
cd /home/inspiration-gx/Documents/adv-svm-work/ebpf-goofing/time-shredr
sudo target/debug/time-shredr --host 127.0.0.1 --port 3001
```

Then open:

```text
http://127.0.0.1:3001/
```

The monitor prints the dashboard URL on startup.

## Why `sudo` is needed

The monitor creates BPF maps and loads BPF programs. On a typical local Linux
machine, that requires elevated privileges or a compatible capability setup.

If you see errors like:

```text
failed to create map `EVENTS`
Operation not permitted
```

you need to run the monitor with the required privileges.

## Forcing visible user transactions

Even if you send no user transactions, `solana-test-validator` will often still
show record cycles because the validator generates internal traffic such as vote
transactions.

To force visible user-driven record activity, use the included TypeScript
example:

- [`examples/send-transfer.ts`](examples/send-transfer.ts)

It:

1. creates a fresh sender keypair
2. requests an airdrop from the local validator
3. creates a fresh recipient keypair
4. sends a local transfer

### Minimal setup for the TypeScript example

Install the JS dependencies once:

```bash
pnpm add @solana/web3.js
pnpm add -D tsx typescript
```

Then run:

```bash
cd /home/inspiration-gx/Documents/adv-svm-work/ebpf-goofing/time-shredr
npx tsx examples/send-transfer.ts
```

Optional custom RPC URL:

```bash
SOLANA_RPC_URL=http://127.0.0.1:8899 npx tsx examples/send-transfer.ts
```

Expected dashboard effect:

- more `record` / `record_batches` activity
- shorter gaps between record cycles
- visible movement in the record-cycle chart and totals

## Current limitations

1. This is currently built around one concrete target binary path:

```text
/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator
```

If that path changes, update the constants and the eBPF attributes.

2. The current probe set is intentionally small.

It does **not** yet trace:

- `Poh::hash`
- `PohService::record_or_hash`
- `solana_sha256_hasher::hashv`

Those may be added later, but they are noisier and less directly useful for a
first dashboard.

3. The current dashboard is a built-in local HTML app served by the Rust
   monitor process, not a Leptos app yet.

That was deliberate to keep the first version simple and end-to-end.

## Future probe candidates

These are the next reasonable hooks if the dashboard needs deeper visibility:

- `solana_entry::poh::Poh::hash`
  - observe raw grinding behavior

- `solana_poh::poh_service::PohService::record_or_hash`
  - observe when the service loop chooses hashing vs recording

- `solana_sha256_hasher::hashv`
  - observe lower-level combined hashing

Those are useful, but they should be added only after deciding what extra
question they answer in the UI.

## Troubleshooting

### The dashboard is live but all metrics stay at zero

Check:

- is `solana-test-validator` actually running?
- does the target path match the exact binary being executed?
- did the monitor attach successfully as root?

### The monitor panics while decoding perf samples

This project already defensively decodes `PerfEvent::Sample` into `PohEvent`,
copying only up to the expected event size and ignoring trailing bytes.

If this breaks again after event schema changes, re-check the userspace decode
path against `PohEvent`.

### The symbols do not resolve

Re-run `nm -C` and `nm` on the exact validator binary you are targeting and
update the mangled symbol names.

### I’m seeing record cycles without sending transactions

That is expected. Local validators still generate internal traffic.

## License

With the exception of eBPF code, `time-shredr` is distributed under either the
[MIT license] or the [Apache License] (version 2.0), at your option.

All eBPF code is distributed under either the terms of the
[GNU General Public License, Version 2] or the [MIT license], at your option.

[Apache license]: LICENSE-APACHE
[MIT license]: LICENSE-MIT
[GNU General Public License, Version 2]: LICENSE-GPL2
