use core::mem;
use std::{mem::MaybeUninit, os::fd::AsRawFd};

use aya::{
    maps::{PerfEventArray, perf::PerfEvent},
    programs::TracePoint,
    util::online_cpus,
};
use ayaa_approach_common::DataShred;
#[rustfmt::skip]
use log::{debug, warn};
use tokio::{io::unix::AsyncFd, signal, task};

fn as_bytes_mut<T>(slot: &mut MaybeUninit<T>) -> &mut [MaybeUninit<u8>] {
    unsafe {
        std::slice::from_raw_parts_mut(
            slot.as_mut_ptr().cast::<MaybeUninit<u8>>(),
            std::mem::size_of::<T>(),
        )
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    env_logger::init();

    // Bump the memlock rlimit. This is needed for older kernels that don't use the
    // new memcg based accounting, see https://lwn.net/Articles/837122/
    let rlim = libc::rlimit {
        rlim_cur: libc::RLIM_INFINITY,
        rlim_max: libc::RLIM_INFINITY,
    };
    let ret = unsafe { libc::setrlimit(libc::RLIMIT_MEMLOCK, &rlim) };
    if ret != 0 {
        debug!("remove limit on locked memory failed, ret is: {ret}");
    }

    // This will include your eBPF object file as raw bytes at compile-time and load it at
    // runtime. This approach is recommended for most real-world use cases. If you would
    // like to specify the eBPF program at runtime rather than at compile-time, you can
    // reach for `Bpf::load_file` instead.
    let mut ebpf = aya::Ebpf::load(aya::include_bytes_aligned!(concat!(
        env!("OUT_DIR"),
        "/ayaa-approach"
    )))?;
    match aya_log::EbpfLogger::init(&mut ebpf) {
        Err(e) => {
            // This can happen if you remove all log statements from your eBPF program.
            warn!("failed to initialize eBPF logger: {e}");
        }
        Ok(logger) => {
            let mut logger =
                tokio::io::unix::AsyncFd::with_interest(logger, tokio::io::Interest::READABLE)?;
            tokio::task::spawn(async move {
                loop {
                    let mut guard = logger.readable_mut().await.unwrap();
                    guard.get_inner_mut().flush();
                    guard.clear_ready();
                }
            });
        }
    }
    let program: &mut TracePoint = ebpf.program_mut("ayaa_approach").unwrap().try_into()?;
    program.load()?;
    program.attach("raw_syscalls", "sys_enter")?;

    let mut perf_array =
        PerfEventArray::try_from(ebpf.take_map("EVENTS").expect("failed to take EVENTS map"))?;

    for cpu in online_cpus().map_err(|err| err.1)? {
        let buf = perf_array.open(cpu, None)?;
        let async_buf = AsyncFd::with_interest(buf, tokio::io::Interest::READABLE)?;

        task::spawn(async move {
            let mut async_buf = async_buf;

            loop {
                let mut guard = async_buf.readable_mut().await.unwrap();
                guard.get_inner_mut().for_each(|event| match event {
                    PerfEvent::Sample { head, tail } => {
                        // Initial manual copy approach kept here for comparison.
                        let mut bytes = [0u8; mem::size_of::<DataShred>()];
                        let head_len = head.len();
                        bytes[..head_len].copy_from_slice(head);
                        bytes[head_len..head_len + tail.len()].copy_from_slice(tail);
                        let data = unsafe { (bytes.as_ptr() as *const DataShred).read_unaligned() };

                        // let mut data = MaybeUninit::<DataShred>::uninit();
                        // let bytes = as_bytes_mut(&mut data);
                        // debug_assert_eq!(head.len() + tail.len(), bytes.len());
                        // for (dst, src) in bytes.iter_mut().zip(head.iter().chain(tail)) {
                        //     dst.write(*src);
                        // }
                        // let data = unsafe { data.assume_init() };

                        let comm_end = data
                            .comm
                            .iter()
                            .position(|&b| b == 0)
                            .unwrap_or(data.comm.len());

                        let comm =
                            core::str::from_utf8(&data.comm[..comm_end]).unwrap_or("<invalid>");

                        println!("pid={} tgid={} comm={}", data.pid, data.tgid, comm);
                    }
                    PerfEvent::Lost { count } => {
                        eprintln!("lost {count} events");
                    }
                });

                guard.clear_ready();
            }
        });
    }

    // let comm_end = event
    //     .comm
    //     .iter()
    //     .position(|&b| b == 0)
    //     .unwrap_or(event.comm.len());
    // let comm = core::str::from_utf8(&event.comm[..comm_end]).unwrap_or("<invalid>");

    // println!(
    //     "pid={} tgid={} sys={} comm={}",
    //     event.pid, event.tgid, event.sysnbr, comm
    // );

    let ctrl_c = signal::ctrl_c();
    println!("Waiting for Ctrl-C...");
    ctrl_c.await?;
    println!("Exiting...");

    Ok(())
}
