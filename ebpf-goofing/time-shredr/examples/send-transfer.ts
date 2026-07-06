import {
  Connection,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  Transaction,
  sendAndConfirmTransaction,
} from "@solana/web3.js";

import dotenv from "dotenv";

dotenv.config();
const RPC_URL = process.env.SOLANA_RPC_URL ?? "http://127.0.0.1:8899";

export type LocalTransferResult = {
  signature: string;
  sender: PublicKey;
  recipient: PublicKey;
};

export async function sendLocalTransfer(
  connection = new Connection(RPC_URL, "confirmed"),
): Promise<LocalTransferResult> {
  const sender = Keypair.generate();
  const recipient = Keypair.generate();

  const airdropSig = await connection.requestAirdrop(
    sender.publicKey,
    2 * LAMPORTS_PER_SOL,
  );
  await connection.confirmTransaction(airdropSig, "confirmed");

  const transaction = new Transaction().add(
    SystemProgram.transfer({
      fromPubkey: sender.publicKey,
      toPubkey: recipient.publicKey,
      lamports: 0.25 * LAMPORTS_PER_SOL,
    }),
  );

  const signature = await sendAndConfirmTransaction(
    connection,
    transaction,
    [sender],
    {
      commitment: "confirmed",
    },
  );

  return {
    signature,
    sender: sender.publicKey,
    recipient: recipient.publicKey,
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  for (let i = 0; i < 500; i++) {
    sendLocalTransfer()
      .then(({ signature, sender, recipient }) => {
        console.log("Transfer sent");
        console.log(`RPC: ${RPC_URL}`);
        console.log(`signature: ${signature}`);
        console.log(`sender: ${sender.toBase58()}`);
        console.log(`recipient: ${recipient.toBase58()}`);
      })
      .catch((error) => {
        console.error("Failed to send local transfer");
        console.error(error);
        process.exitCode = 1;
      });
  }
}
