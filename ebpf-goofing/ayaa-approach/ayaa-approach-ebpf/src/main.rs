#![no_std]
#![no_main]

use core::error::Error;

use aya_ebpf::{
    EbpfContext,
    // btf_maps::PerfEventArray,
    helpers::bpf_get_current_comm,
    macros::{map, tracepoint},
    maps::PerfEventArray,
    programs::TracePointContext,
};
use aya_log_ebpf::info;
use ayaa_approach_common::DataShred;

#[map]
static EVENTS: PerfEventArray<DataShred> = PerfEventArray::new(0);

#[tracepoint]
pub fn ayaa_approach(ctx: TracePointContext) -> u32 {
    match try_ayaa_approach(ctx) {
        Ok(ret) => ret,
        Err(ret) => ret,
    }
}

fn try_ayaa_approach(ctx: TracePointContext) -> Result<u32, u32> {
    let mut comm16 = [0u8; 16];
    unsafe {
        match bpf_get_current_comm() {
            Ok(value) => comm16 = value,
            Err(_some_error) => (),
        }

        // comm16 = bpf_get_current_comm().unwrap();
    }

    let mut comm = [0u8; 20];
    comm[..16].copy_from_slice(&comm16);

    // let sysnbr: i64 = unsafe { ctx.read_at::<i64>(0).expect("failed to read") };

    let data_shred = DataShred {
        pid: ctx.pid(),
        tgid: ctx.tgid(),
        comm,
    };

    EVENTS.output(&ctx, &data_shred, 0);

    // info!(
    //     &ctx,
    //     "tracepoint sys_enter called pid={} tgid={}",
    //     ctx.pid(),
    //     ctx.tgid(),
    // );
    Ok(0)
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 13] = *b"Dual MIT/GPL\0";
