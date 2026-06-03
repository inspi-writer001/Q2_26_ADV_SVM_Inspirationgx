#![no_std]

#[repr(C)]
#[derive(Copy, Clone)]
pub struct DataShred {
    pub pid: u32,
    pub tgid: u32,
    pub comm: [u8; 20],
}
