#![no_std]
#![no_main]

use aya_ebpf::{
    bindings::xdp_action,
    macros::{map, xdp},
    maps::{PerfEventArray, XskMap},
    programs::XdpContext,
};
use aya_log_ebpf::info;
use packet_router_common::network_types::{
    self,
    eth::{EthHdr, EtherType},
    ip::{IpProto, Ipv4Hdr},
    udp::UdpHdr,
};

use packet_router_common::{NUM_PROPOSERS, PSHRED_HEADER_LEN, PshredHeader};

#[map]
static EVENTS: PerfEventArray<PshredHeader> = PerfEventArray::new(0);

// one AF_XDP socket slot per proposer; slot 0 is unused since proposer_index is 1..=NUM_PROPOSERS
#[map]
static PROPOSER_SOCKS: XskMap = XskMap::with_max_entries(NUM_PROPOSERS + 1, 0);

#[xdp]
pub fn packet_router(ctx: XdpContext) -> u32 {
    match try_packet_router(ctx) {
        Ok(ret) => ret,
        Err(_) => xdp_action::XDP_ABORTED,
    }
}

fn try_packet_router(ctx: XdpContext) -> Result<u32, u32> {
    // info!(&ctx, "received a packet");

    // --- Ethernet ---
    let eth = unsafe { read_pointer_at::<EthHdr>(&ctx, 0) }.map_err(|_| xdp_action::XDP_ABORTED)?;
    if unsafe { (*eth).ether_type } != EtherType::Ipv4.into() {
        // info!(&ctx, "not an Ethernet packet");
        return Ok(xdp_action::XDP_PASS);
    }

    // --- IPv4 ---
    let ip = unsafe {
        read_pointer_at::<Ipv4Hdr>(&ctx, EthHdr::LEN).map_err(|_| xdp_action::XDP_ABORTED)?
    };
    let source_address = u32::from_be_bytes(unsafe { (*ip).src_addr });

    if unsafe { (*ip).proto } != IpProto::Udp.into() {
        // info!(&ctx, "but not a UDP packet");
        return Ok(xdp_action::XDP_PASS);
    }

    let udp_header_would_be_at = EthHdr::LEN + Ipv4Hdr::LEN;
    let udp = unsafe {
        read_pointer_at::<UdpHdr>(&ctx, udp_header_would_be_at)
            .map_err(|_| xdp_action::XDP_ABORTED)?
    };

    // extract the length of the actual udp payload from total udp.len [header len + payload]
    let payload_len =
        unsafe { (u16::from_be_bytes((*udp).len) as usize).saturating_sub(UdpHdr::LEN) };

    if payload_len < PSHRED_HEADER_LEN {
        // info!(&ctx, "too short to be a pshred");
        return Ok(xdp_action::XDP_PASS);
    }

    // --- pshred header ---
    let pshred_offset = udp_header_would_be_at + UdpHdr::LEN;
    let hdr = unsafe {
        read_pointer_at::<PshredHeader>(&ctx, pshred_offset).map_err(|_| xdp_action::XDP_ABORTED)?
    };

    // READ proposer_index — this is the demux key
    let proposer_index = u32::from_le(unsafe { (*hdr).proposer_index });
    if proposer_index == 0 || proposer_index > NUM_PROPOSERS {
        return Ok(xdp_action::XDP_DROP); // invalid proposer index
    }

    let actual_data = unsafe {
        PshredHeader {
            cycle: u64::from_le((*hdr).cycle),
            epoch: u64::from_le((*hdr).epoch),
            h: (*hdr).h,
            i: u32::from_le((*hdr).i),
            proposer_index: (*hdr).proposer_index,
            rt: (*hdr).rt,
            sig: (*hdr).sig,
            t: u64::from_le((*hdr).t),
        }
    };

    // notify userspace of the parsed header (best-effort, current CPU's ring buffer)
    EVENTS.output(&ctx, &actual_data, 0);

    info!(&ctx, "source address {}", source_address);
    // route the packet itself to the AF_XDP socket registered for this proposer.
    // falls back to XDP_PASS (rather than dropping) until userspace binds a socket
    // into PROPOSER_SOCKS for every proposer index.
    let action = PROPOSER_SOCKS
        .redirect(proposer_index, xdp_action::XDP_PASS as u64)
        .unwrap_or(xdp_action::XDP_PASS);

    Ok(action)
}

/// given a pointer and what offset to read off at, it does a bound and length check to prevent reading garbage data
#[inline(always)]
unsafe fn read_pointer_at<T>(ctx: &XdpContext, read_offset: usize) -> Result<*const T, ()> {
    let data_read_begins_at = ctx.data();
    let data_ends_at = ctx.data_end();

    // we calculate the length of the structure we're particularly interested in reading currently
    // where the data begins in memory + how far away from that are we starting the read from + the size of data we want to read
    let structure_end = data_read_begins_at + read_offset + core::mem::size_of::<T>();

    // structure we're trying to read must be within the total length of the packet received [ctx.data_end()]
    if structure_end > data_ends_at {
        return Err(());
    }

    // we can now safely return the address we want to read from and at what offset after boundary checks
    let target_type = (data_read_begins_at + read_offset) as *const T;
    Ok(target_type)
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 13] = *b"Dual MIT/GPL\0";
