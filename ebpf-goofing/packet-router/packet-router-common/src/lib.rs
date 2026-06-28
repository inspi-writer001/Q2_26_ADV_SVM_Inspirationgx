#![no_std]

pub use network_types;

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct PshredHeader {
    pub epoch: u64,          // epoch
    pub cycle: u64,          // cycle  (nanosecond_unix_ts / 50_000_000)
    pub proposer_index: u32, // proposer index 1–16  ← j from constellation whitepaper
    pub t: u64,              // pslice index
    pub i: u32,              // shred index 1–256
    pub h: [u8; 32],         // tx list hash commitment
    pub rt: [u8; 32],        // Merkle root
    pub sig: [u8; 64],       // σt proposer signature
                             // (di, πi) follows at offset 160+, variable length
}

pub const PSHRED_HEADER_LEN: usize = core::mem::size_of::<PshredHeader>();
pub const NUM_PROPOSERS: u32 = 16;
