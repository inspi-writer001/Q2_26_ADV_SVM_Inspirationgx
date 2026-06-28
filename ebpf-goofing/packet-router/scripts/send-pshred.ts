// Sends randomized UDP packets shaped like PshredHeader (packet-router-common/src/lib.rs)
// to exercise the packet-router XDP program's demux path.
//
// Run this script from a *different host* than the one running packet-router - traffic a machine sends
// to its own interface address gets routed via `lo` and never reaches that interface's XDP
// hook, so a same-host test will look like nothing happened even with correct code.
//
//   npx tsx scripts/send-pshred.ts --host 172.20.10.5<ip.of.the.computer.running.the.ebpf.program> --port 9999 --count 100 --interval 200

import dgram from "node:dgram";
import { randomBytes } from "node:crypto";
import { parseArgs } from "node:util";

const NUM_PROPOSERS = 16;
const PSHRED_HEADER_LEN = 160; // epoch+cycle+proposer_index+t+i+h+rt+sig, see lib.rs

const { values: args } = parseArgs({
  options: {
    host: { type: "string", default: "127.0.0.1" },
    port: { type: "string", default: "9999" },
    count: { type: "string", default: "50" },
    interval: { type: "string", default: "200" }, // ms between packets
  },
});

const host = args.host!;
const port = Number(args.port);
const count = Number(args.count);
const interval = Number(args.interval);

// Mirrors `#[repr(C, packed)] struct PshredHeader` field-for-field, all multi-byte
// integers little-endian to match the `u32::from_le`/`u64::from_le` reads in
// packet-router-ebpf/src/main.rs.
function buildPshredPacket(proposerIndex: number): Buffer {
  const buf = Buffer.alloc(PSHRED_HEADER_LEN);
  let offset = 0;

  buf.writeBigUInt64LE(BigInt(Math.floor(Math.random() * 1_000_000)), offset); // epoch
  offset += 8;
  buf.writeBigUInt64LE(BigInt(Math.floor(Date.now() / 50)), offset); // cycle
  offset += 8;
  buf.writeUInt32LE(proposerIndex, offset); // proposer_index - the demux key
  offset += 4;
  buf.writeBigUInt64LE(BigInt(Math.floor(Math.random() * 256)), offset); // t (pslice index)
  offset += 8;
  buf.writeUInt32LE(Math.floor(Math.random() * 256) + 1, offset); // i (shred index)
  offset += 4;

  randomBytes(32).copy(buf, offset); // h: tx list hash commitment
  offset += 32;
  randomBytes(32).copy(buf, offset); // rt: merkle root
  offset += 32;
  randomBytes(64).copy(buf, offset); // sig: proposer signature
  offset += 64;

  return buf;
}

const socket = dgram.createSocket("udp4");
let sent = 0;

const timer = setInterval(() => {
  if (sent >= count) {
    clearInterval(timer);
    socket.close();
    return;
  }

  const proposerIndex = 1 + Math.floor(Math.random() * NUM_PROPOSERS);
  const packet = buildPshredPacket(proposerIndex);

  socket.send(packet, port, host, (err) => {
    if (err) console.error(`send failed: ${err.message}`);
  });

  console.log(
    `sent #${sent + 1}/${count}: proposer_index=${proposerIndex} -> ${host}:${port}`,
  );
  sent += 1;
}, interval);
