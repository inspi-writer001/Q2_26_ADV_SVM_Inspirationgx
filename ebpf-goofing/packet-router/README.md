# packet-router

An XDP packet router built with [Aya](https://aya-rs.dev), written while learning eBPF/XDP/AF_XDP from scratch.

## What this is

### Instructions

**_Implement an XDP packet router that demultiplexes by a source identifier field in the
UDP payload header, using the pshred format described in the Constellation whitepaper https://drive.google.com/file/d/1MiGlZ_OORdnq6znkVQ5LrenBF3kyBIWf/view as
the target specification._**

The `PshredHeader`
layout in [`packet-router-common/src/lib.rs`](packet-router-common/src/lib.rs) mirrors a typical pshred header built from the field names/comments that exist in the codebase (`epoch`, `cycle`,
`proposer_index` aka `j`, pslice index `t`, shred index `i`, hash commitment `h`, merkle root
`rt`, signature `sig`). The "source identifier field" is `proposer_index` - a proposer ID in
`1..=16` - and that's the value the router demultiplexes on.

### Running this project

```bash
RUST_LOG=info cargo run --release -- --iface <your-interface>

# or just
RUST_LOG=info cargo run
```

Needs root (or `CAP_BPF`/`CAP_NET_RAW`/`CAP_NET_ADMIN`/`CAP_PERFMON`) to load the XDP program
and open AF_XDP sockets:

```bash
sudo RUST_LOG=info cargo run -- --iface wlo1
```

## Background study

### eBPF / XDP

XDP (eXpress Data Path) is a hook in the Linux kernel's network driver, as early as it gets -
before the kernel even builds the `skb` data structure it normally wraps every packet in. An
XDP program is a small sandboxed eBPF program that runs once per incoming packet at that hook
and returns one of a handful of fixed verdicts: `XDP_PASS` (continue up the normal network
stack as if nothing happened), `XDP_DROP` (discard it, no further cost), `XDP_TX` (bounce it
back out the same NIC), or `XDP_REDIRECT` (hand it to some other destination chosen by the
program - a different NIC, a different CPU, or a userspace socket).

Only `XDP_REDIRECT` lets the _destination_ depend on program logic. That distinction matters
a lot here - it's the difference between a program that merely _inspects_ packets and one
that actually _routes_ them (see "Bugs found along the way" below for where this bit us).

### Aya

[Aya](https://aya-rs.dev) is a Rust eBPF toolchain: write the eBPF program as normal-looking
`#![no_std]` Rust (compiled to BPF bytecode and loaded into the kernel), and write the
userspace loader as a normal Rust binary that talks to the kernel via Aya's `aya` crate. No
libbpf/clang/C toolchain needed. This project is two crates plus a shared one:

- [`packet-router-ebpf`](packet-router-ebpf/src/main.rs) - the actual XDP program, runs in
  the kernel.
- [`packet-router`](packet-router/src/main.rs) - the userspace loader: loads the eBPF
  program, attaches it to an interface, and sets up the AF_XDP sockets it redirects into.
- [`packet-router-common`](packet-router-common/src/lib.rs) - the `PshredHeader` layout,
  shared by both sides so they agree on the wire format.

### AF_XDP, UMEM, and the four rings

`XDP_REDIRECT`'s most relevant destination for this project is an **AF_XDP socket** (`xsk`
for short - "XDP socket," not pronounced as a word). It's a special socket type built for
high-throughput packet delivery: instead of the kernel building an `skb`, walking the
protocol stack, and copying the packet into a normal socket buffer, the _redirecting XDP
program_ hands the packet straight into memory the userspace process already owns and is
watching. Far fewer copies, far less kernel bookkeeping, per packet.

That shared memory pool is called a **UMEM** - just a slab of RAM, registered with the
kernel up front, carved into fixed-size frames (4096 bytes each, here). Four small ring
buffers coordinate who owns which frame at any moment, so neither side needs a syscall just
to hand a frame to the other:

```
 userspace                          kernel/driver
     |                                    |
     |--- Fill ring: "here are empty -->  |   (loan empty frames in)
     |     frames you can use"            |
     |                                    |
     |<-- RX ring: "packet landed  ------ |   (kernel hands filled frames back)
     |     in frame N, length L"          |
     |                                    |
     |--- TX ring: "please send  ------>  |   (only needed when transmitting)
     |     frame N out"                   |
     |                                    |
     |<-- Completion ring: "done with --- |   (only needed alongside TX)
     |     frame N, reuse it"             |
```

This router only ever _receives_, so it only ever uses the Fill and RX rings - TX/Completion
are unused.

### The queue constraint, and why this router shares one UMEM across 16 sockets

An AF*XDP socket isn't bound to "an interface" in general - it's bound to one specific
**(interface, RX queue)** pair, and the kernel only allows \_one* socket to be the registered
owner of a given queue's fill/completion ring at a time. A second, fully independent UMEM
trying to bind to the same `(interface, queue)` fails outright (we hit this - see below).

The kernel's supported way to get _multiple_ sockets consuming from the _same_ queue is
`XDP_BIND_SHARED_UMEM`: one "primary" socket registers the UMEM and owns the fill/completion
ring, and any number of additional sockets bind to the same queue referencing that primary,
each getting its own independent RX ring while drawing frames from the one shared pool. This
is exactly the shape this router needs - 16 proposers, each wanting its own RX ring so the
eBPF redirect can target a specific one, but only one physical queue (this NIC, like most,
reports a single combined RX queue) to share between them. See
[`packet-router/src/xsk.rs`](packet-router/src/xsk.rs) for the implementation.

### XskMap

`XskMap` is the map type that makes `XDP_REDIRECT` able to target a _specific_ AF_XDP socket
rather than "whichever one is listening." It's an array of socket file descriptors, indexed
by whatever key the eBPF program computes - here, `proposer_index`. The userspace loader
populates it (`XskMap::set(index, fd, flags)`); the eBPF program reads from it
(`PROPOSER_SOCKS.redirect(proposer_index, fallback)`).

## Architecture walkthrough

[`packet-router-ebpf/src/main.rs`](packet-router-ebpf/src/main.rs), per packet:

1. Bounds-checked read of the Ethernet header (`read_pointer_at`, checking against
   `ctx.data()`/`ctx.data_end()`); bail to `XDP_PASS` if it's not IPv4.
2. Same for the IPv4 header; bail to `XDP_PASS` if the protocol isn't UDP.
3. Same for the UDP header; compute the payload length from `udp.len - UdpHdr::LEN`, bail to
   `XDP_PASS` if it's shorter than a `PshredHeader`.
4. Read the `PshredHeader` at the start of the UDP payload, byte-swap every multi-byte
   integer field with `from_le` (the wire format is little-endian), and validate
   `proposer_index` is in `1..=NUM_PROPOSERS` - `XDP_DROP` if not.
5. Emit the parsed header to a `PerfEventArray` for userspace-side logging/observability
   (best-effort, not the routing decision).
6. `PROPOSER_SOCKS.redirect(proposer_index, XDP_PASS)` - the actual routing decision. Success
   returns `XDP_REDIRECT` to whichever AF_XDP socket is registered at that index; failure
   (nothing registered yet) falls back to `XDP_PASS` rather than silently dropping traffic.

[`packet-router/src/xsk.rs`](packet-router/src/xsk.rs), once at startup
(`XskFanout::bind`):

1. Allocate one page-aligned UMEM area sized for `16 proposers × 16 frames × 4096 bytes`.
2. Register it (`Umem::new`), resolve the target interface (`IfInfo::from_name`).
3. Open the primary socket (`Socket::with_shared`, reusing the UMEM's own fd), claim the
   fill/completion ring (`Umem::fq_cq`), then bind _that_ socket to `(iface, queue 0)` with a
   throwaway 1-entry RX ring (it never reads from it - see "Bugs found along the way").
4. Loan every frame in the pool to the kernel via the fill ring.
5. For each of the 16 proposers: open a fresh socket (`Socket::new`), configure its own RX
   ring, bind it to the same `(iface, queue 0)` - `xdpilone` detects the fd differs from the
   primary's and sets `XDP_BIND_SHARED_UMEM` automatically.

[`packet-router/src/main.rs`](packet-router/src/main.rs) then registers each of the 16
sockets' fds into `PROPOSER_SOCKS` at its proposer index, and spawns one thread per proposer
running `Endpoint::run` - a polling loop that reads its RX ring, logs what arrived, and hands
consumed frames back to the _shared_ fill ring (behind a `Mutex`, since all 16 threads return
frames to the same pool).

## Bugs found along the way

Roughly in the order they surfaced - each one changed the design, not just a line of code.

1. **It wasn't routing anything.** The first working version parsed and validated every
   field correctly but always returned `XDP_PASS` - the only place `proposer_index` was used
   was to pick which slot of a `PerfEventArray` got a copy of the header. The packet's actual
   fate never depended on the demux key. Fix: `XDP_REDIRECT` via an `XskMap`, as above.

2. **`PerfEventArray::output_at_index` was misused as a demux mechanism.** Its `index`
   argument isn't a logical bucket key - it's a _CPU index_ into the perf ring buffer array
   (confirmed by reading `aya-ebpf`'s source), and `aya`'s loader clamps that map's
   `max_entries` to the host's CPU count. Using `proposer_index` (1-16) as a CPU index meant
   events for any proposer beyond the core count would silently fail to emit. Fixed by
   switching to plain `.output()` (current CPU, used for telemetry only) and doing the actual
   demuxing through `XskMap` instead.

3. **Endianness was applied inconsistently.** Only `proposer_index` was being byte-swapped
   (`u32::from_le`); `epoch`/`cycle`/`t`/`i` were copied raw. Fixed by applying `from_le` to
   every multi-byte integer field (the two 32-byte hash fields and the 64-byte signature are
   raw bytes, not integers, so they don't need it).

4. **`EBUSY` binding the second proposer's socket.** The first version gave each proposer its
   own fully independent `Umem`, each trying to bind to `(iface, queue 0)`. The kernel only
   allows one such owner per `(interface, queue)` pair - proposer 1's bind claimed it,
   proposer 2's failed. Fixed by moving to the shared-UMEM design described above.

5. **`EBADF` binding the proposer sockets, even after fix #4.** `Umem::fq_cq` only sets up
   the fill/completion rings in memory - it doesn't itself issue the `bind(2)` syscall that
   associates the primary socket with `(iface, queue 0)` at the kernel level. Without that
   bind, the primary's fd had a registered UMEM but no actual queue association, so the
   proposer sockets' `XDP_BIND_SHARED_UMEM` binds had nothing valid to reference. Fixed by
   explicitly binding the primary socket too, with a throwaway 1-entry RX ring it never reads
   from, purely so the bind call itself succeeds.

## Testing

XDP needs packets to actually arrive over the wire at the target interface - it cannot be
exercised by a process sending traffic to its own address, because the kernel routes
same-host traffic to a local IP via `lo` and it never reaches the real interface's RX path
at all (confirmed on this machine: `ip route get <wlo1-ip>` resolves `dev lo`). So testing
needs a second device on the same network.

[`scripts/send-pshred.ts`](scripts/send-pshred.ts) sends UDP packets shaped like
`PshredHeader` (matching its `#[repr(C, packed)]` field layout byte-for-byte, little-endian)
with a randomized `proposer_index` in `1..=16`, from a second machine (in practice: an
Android phone running Termux + Node, on the same Wi-Fi/hotspot network) targeting the test
machine's real interface IP:

```bash
npx tsx scripts/send-pshred.ts --host <target-iface-ip> --port 9999 --count 100 --interval 200
```

A successful run looks like `proposer N: K bytes redirected to this AF_XDP socket` printed
on the router side, for whichever proposer index each sent packet carried.

## Status

Compiles clean (`cargo build`, `cargo clippy`) on both debug and release. The AF_XDP fan-out
(bugs #4 and #5 above) is the current point of progress - bug #5's fix addresses the failure
mode observed so far, but hasn't yet been confirmed against a live two-device test on real
hardware. If it surfaces another bind-time error, the next step is `strace -f -e
trace=socket,setsockopt,bind` around the loader process to see exactly which call fails and
with what arguments, rather than continuing to reason about it from source alone.

## Prerequisites

1. stable rust toolchains: `rustup toolchain install stable`
1. nightly rust toolchains: `rustup toolchain install nightly --component rust-src`
1. (if cross-compiling) rustup target: `rustup target add ${ARCH}-unknown-linux-musl`
1. (if cross-compiling) LLVM: (e.g.) `brew install llvm` (on macOS)
1. bpf-linker: `cargo install bpf-linker` (`--no-default-features` on macOS)

## Build & Run

Use `cargo build`, `cargo check`, etc. as normal. Run your program with:

```shell
cargo run --release
```

Cargo build scripts are used to automatically build the eBPF correctly and include it in the
program.

## Cross-compiling on macOS

Cross compilation should work on both Intel and Apple Silicon Macs.

```shell
cargo build --package packet-router --release \
  --target=${ARCH}-unknown-linux-musl \
  --config=target.${ARCH}-unknown-linux-musl.linker=\"rust-lld\"
```

The cross-compiled program `target/${ARCH}-unknown-linux-musl/release/packet-router` can be
copied to a Linux server or VM and run there.

## License

With the exception of eBPF code, packet-router is distributed under the terms
of either the [MIT license] or the [Apache License] (version 2.0), at your
option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this crate by you, as defined in the Apache-2.0 license, shall
be dual licensed as above, without any additional terms or conditions.

### eBPF

All eBPF code is distributed under either the terms of the
[GNU General Public License, Version 2] or the [MIT license], at your
option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this project by you, as defined in the GPL-2 license, shall be
dual licensed as above, without any additional terms or conditions.

[Apache license]: LICENSE-APACHE
[MIT license]: LICENSE-MIT
[GNU General Public License, Version 2]: LICENSE-GPL2
