#![no_std]

// User Interface constraints
pub const TICKS_PER_SLOT: u64 = 64;
pub const RECENT_EVENTS_LIMIT: usize = 160;
pub const RECENT_TICKS_LIMIT: usize = 256;
pub const RECENT_SLOTS_LIMIT: usize = 12;
pub const RECENT_RECORD_CYCLES_LIMIT: usize = 32;

pub const EVENT_KIND_TICK: u8 = 1;
pub const EVENT_KIND_RECORDER_RECORD: u8 = 2;
pub const EVENT_KIND_RECORD_BATCHES: u8 = 3;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct PohEvent {
    pub ts_ns: u64,
    pub pid: u32,
    pub tgid: u32,
    pub cpu: u32,
    pub kind: u8,
    pub _reserved: [u8; 3],
}

impl PohEvent {
    pub const fn new(ts_ns: u64, pid: u32, tgid: u32, cpu: u32, kind: u8) -> Self {
        Self {
            ts_ns,
            pid,
            tgid,
            cpu,
            kind,
            _reserved: [0; 3],
        }
    }
}

pub fn kind_label(kind: u8) -> &'static str {
    match kind {
        EVENT_KIND_TICK => "tick",
        EVENT_KIND_RECORDER_RECORD => "recorder_record",
        EVENT_KIND_RECORD_BATCHES => "record_batches",
        _ => "unknown",
    }
}
