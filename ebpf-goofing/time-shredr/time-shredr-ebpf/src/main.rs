#![no_std]
#![no_main]

use aya_ebpf::{
    helpers::{bpf_get_current_pid_tgid, bpf_get_smp_processor_id, bpf_ktime_get_ns},
    macros::{map, uprobe},
    maps::PerfEventArray,
    programs::ProbeContext,
};
use time_shredr_common::{
    EVENT_KIND_RECORD_BATCHES, EVENT_KIND_RECORDER_RECORD, EVENT_KIND_TICK, PohEvent,
};

#[map]
static EVENTS: PerfEventArray<PohEvent> = PerfEventArray::new(0);

#[uprobe(
    path = "/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator",
    function = "_ZN12solana_entry3poh3Poh4tick17hdef92ea2f92866ecE"
)]
pub fn poh_tick(ctx: ProbeContext) -> u32 {
    emit_event(&ctx, EVENT_KIND_TICK)
}

#[uprobe(
    path = "/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator",
    function = "_ZN10solana_poh12poh_recorder11PohRecorder6record17h034c4c0f2780a012E"
)]
pub fn poh_recorder_record(ctx: ProbeContext) -> u32 {
    emit_event(&ctx, EVENT_KIND_RECORDER_RECORD)
}

#[uprobe(
    path = "/home/inspiration-gx/Documents/agave/target/debug/solana-test-validator",
    function = "_ZN12solana_entry3poh3Poh14record_batches17hedd65e8e61472832E"
)]
pub fn poh_record_batches(ctx: ProbeContext) -> u32 {
    emit_event(&ctx, EVENT_KIND_RECORD_BATCHES)
}

fn emit_event(ctx: &ProbeContext, kind: u8) -> u32 {
    let pid_tgid = bpf_get_current_pid_tgid();
    let event = PohEvent::new(
        unsafe { bpf_ktime_get_ns() },
        pid_tgid as u32,
        (pid_tgid >> 32) as u32,
        unsafe { bpf_get_smp_processor_id() as u32 },
        kind,
    );
    EVENTS.output(ctx, &event, 0);
    0
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 13] = *b"Dual MIT/GPL\0";
