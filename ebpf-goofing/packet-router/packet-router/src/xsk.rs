use std::ffi::CString;
use std::num::NonZeroU32;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use anyhow::Context as _;
use xdpilone::{BufIdx, DeviceQueue, IfInfo, RingRx, Socket, SocketConfig, Umem, UmemConfig};

const FRAME_SIZE: u32 = 4096;
const FRAMES_PER_ENDPOINT: u32 = 16;
const RX_RING_SIZE: u32 = 16;

fn xsk_err<T>(result: Result<T, xdpilone::Errno>, context: &str) -> anyhow::Result<T> {
    result.map_err(|e| anyhow::anyhow!("{context}: {e}"))
}

// `Umem`/`DeviceQueue` hold raw pointers into the mmap'd UMEM and rings, which makes them
// `!Send`/`!Sync` by default. That's overly conservative for us: access is always serialized
// through the `Mutex` in `Shared`, so there's never concurrent *unsynchronized* access.
pub struct Shared {
    umem: Umem,
    device: DeviceQueue,
}
unsafe impl Send for Shared {}

/// One AF_XDP socket's RX half. Each proposer gets its own, so the kernel can redirect to a
/// specific proposer independently of the others - but they all draw free buffers from, and
/// return consumed ones to, the same shared fill ring (see `Shared`/`XskFanout`).
pub struct Endpoint {
    rx: RingRx,
}
unsafe impl Send for Endpoint {}

/// A shared-UMEM AF_XDP fan-out on a single `(interface, queue)` pair.
///
/// AF_XDP only allows *one* socket to own a given queue's fill/completion ring at a time - a
/// second, independently-created `Umem` bound to the same queue fails with `EBUSY`. To get N
/// independent sockets (one per proposer, each its own RX ring, so the eBPF `XskMap` redirect
/// can target a specific proposer) on the one queue this NIC has, they all have to share a
/// single `Umem` and a single fill/completion ring, registered through one "primary" socket.
pub struct XskFanout {
    shared: Arc<Mutex<Shared>>,
}

impl XskFanout {
    /// Sets up the shared UMEM/fill/completion ring, then one additional AF_XDP socket per
    /// endpoint, each with its own RX ring bound to the same `(iface, queue_id)`. Returns the
    /// fan-out handle (needed by `Endpoint::run`) plus one `(fd, Endpoint)` pair per index in
    /// `0..num_endpoints`, in order - the caller maps these to whatever logical keys (e.g.
    /// proposer indices) it's registering into the eBPF redirect map.
    pub fn bind(
        iface: &str,
        queue_id: u32,
        num_endpoints: u32,
    ) -> anyhow::Result<(Self, Vec<(i32, Endpoint)>)> {
        let frame_count = FRAMES_PER_ENDPOINT * num_endpoints;
        let area_len = (FRAME_SIZE * frame_count) as usize;

        // `Umem::new` requires a page-aligned area that outlives the socket; we leak it for the
        // lifetime of the process, same as xdpilone's own examples do.
        let layout = std::alloc::Layout::from_size_align(area_len, 4096)
            .expect("valid layout for the umem area");
        // Safety: `layout` has non-zero size and a valid (power-of-two) alignment.
        let raw = unsafe { std::alloc::alloc(layout) };
        let mem = NonNull::new(raw).expect("umem area allocation failed");
        let mem = NonNull::slice_from_raw_parts(mem, area_len);

        let config = UmemConfig {
            fill_size: frame_count,
            complete_size: frame_count,
            frame_size: FRAME_SIZE,
            headroom: 0,
            flags: 0,
        };
        // Safety: `mem` points into the leaked, page-aligned `area` above, which stays valid
        // for the rest of the process.
        let umem = xsk_err(unsafe { Umem::new(config, mem) }, "registering UMEM")?;

        let ifname = CString::new(iface).context("interface name contains a NUL byte")?;
        let mut info = IfInfo::invalid();
        xsk_err(
            info.from_name(&ifname),
            &format!("resolving interface {iface}"),
        )?;
        info.set_queue(queue_id);

        // The primary socket: it owns the fill/completion ring for this queue, but doesn't
        // receive packets itself (no rx/tx ring of its own).
        let primary = xsk_err(
            Socket::with_shared(&info, &umem),
            "opening primary AF_XDP socket",
        )?;
        let mut device = xsk_err(
            umem.fq_cq(&primary),
            "claiming fill/completion ring for this queue",
        )?;

        // `fq_cq` only sets up the fill/completion rings in memory - it does not itself bind
        // the primary socket to (iface, queue_id) at the kernel level. `bind()` requires at
        // least one of rx/tx to be configured, so we give it a throwaway 1-entry rx ring it
        // never actually reads from, purely so the bind below succeeds. Without this, the
        // proposer sockets' shared-umem binds below fail with EBADF: there's nothing bound
        // for them to share yet.
        let primary_rxtx = xsk_err(
            umem.rx_tx(
                &primary,
                &SocketConfig {
                    rx_size: NonZeroU32::new(1),
                    tx_size: None,
                    bind_flags: 0,
                },
            ),
            "configuring primary socket's placeholder rx ring",
        )?;
        xsk_err(
            umem.bind(&primary_rxtx),
            "binding primary socket to interface/queue",
        )?;

        // Loan every frame to the kernel up front so it has somewhere to land packets.
        {
            let mut filler = device.fill(frame_count);
            let offsets = (0..frame_count).map(|i| umem.frame(BufIdx(i)).unwrap().offset);
            filler.insert(offsets);
            filler.commit();
        }

        let mut endpoints = Vec::with_capacity(num_endpoints as usize);
        for _ in 0..num_endpoints {
            // A fresh fd, distinct from `primary`'s. Binding it to the same (iface, queue_id)
            // with a umem fd that differs from its own makes xdpilone set XDP_BIND_SHARED_UMEM
            // for us, which is what avoids the EBUSY that two independent primaries would hit.
            let sock = xsk_err(Socket::new(&info), "opening proposer AF_XDP socket")?;
            let rxtx = xsk_err(
                umem.rx_tx(
                    &sock,
                    &SocketConfig {
                        rx_size: NonZeroU32::new(RX_RING_SIZE),
                        tx_size: None,
                        bind_flags: 0,
                    },
                ),
                "configuring rx ring",
            )?;
            let rx = xsk_err(rxtx.map_rx(), "mapping rx ring")?;
            xsk_err(umem.bind(&rxtx), "binding socket to interface/queue")?;

            let fd = sock.as_raw_fd();
            endpoints.push((fd, Endpoint { rx }));
        }

        let shared = Arc::new(Mutex::new(Shared { umem, device }));
        Ok((Self { shared }, endpoints))
    }

    pub fn shared(&self) -> Arc<Mutex<Shared>> {
        self.shared.clone()
    }
}

impl Endpoint {
    /// Blocks forever, printing a line for every packet the eBPF program redirects to this
    /// socket. This is intentionally a simple polling loop (no epoll/io_uring) for clarity.
    pub fn run(mut self, proposer_index: u32, shared: Arc<Mutex<Shared>>) {
        let mut consumed = Vec::with_capacity(RX_RING_SIZE as usize);
        loop {
            consumed.clear();
            {
                let mut reader = self.rx.receive(RX_RING_SIZE);
                while let Some(desc) = reader.read() {
                    let frame_idx = (desc.addr / FRAME_SIZE as u64) as u32;
                    println!(
                        "proposer {proposer_index}: {} bytes redirected to this AF_XDP socket",
                        desc.len
                    );
                    consumed.push(frame_idx);
                }
                reader.release();
            }

            if consumed.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }

            // Hand the frames we just consumed back to the shared fill ring so the kernel can
            // reuse them - for any proposer, not just this one.
            let mut guard = shared.lock().unwrap();
            let offsets: Vec<u64> = consumed
                .iter()
                .map(|&idx| guard.umem.frame(BufIdx(idx)).unwrap().offset)
                .collect();
            let mut filler = guard.device.fill(offsets.len() as u32);
            filler.insert(offsets.into_iter());
            filler.commit();
        }
    }
}
