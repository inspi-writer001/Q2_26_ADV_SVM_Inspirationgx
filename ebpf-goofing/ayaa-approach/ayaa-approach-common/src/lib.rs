#![no_std]

#[repr(C)]
#[derive(Copy, Clone)]
pub struct DataShred {
    pub pid: u32,
    pub tgid: u32,
    pub comm: [u8; 20],
}

// #[repr(C)]
// #[derive(Copy, Clone)]
// pub struct DataShred {
//     pub pid: u32,
//     pub tgid: u32,
//     pub sysnbr: u64,
//     pub comm: [u8; 16],
// }

// #[repr(C)]
// #[derive(Clone, Copy, Debug)]
// pub struct Shred {
//     pub slot: u64,
//     pub proposer_index: u32,
//     pub shred_index: u32,
//     pub commitment: [u8; 32],
//     pub shred_data: [u8; SHRED_DATA_BYTES],
//     pub witness_len: u8,
//     pub witness: [[u8; 32]; MAX_WITNESS_LEN],
//     pub proposer_sig: [u8; 64],
// }
