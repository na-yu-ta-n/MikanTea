import type { Profile } from "../types";

const KEYWORD = "MikanTeaInvite";

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    c = CRC_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function makeTextChunk(keyword: string, text: string): Uint8Array {
  const enc = new TextEncoder();
  const kwBytes = enc.encode(keyword);
  const txtBytes = enc.encode(text);
  const data = new Uint8Array(kwBytes.length + 1 + txtBytes.length);
  data.set(kwBytes, 0);
  data[kwBytes.length] = 0;
  data.set(txtBytes, kwBytes.length + 1);

  const chunk = new Uint8Array(4 + 4 + data.length + 4);
  const view = new DataView(chunk.buffer);
  view.setUint32(0, data.length, false);
  chunk.set(enc.encode("tEXt"), 4);
  chunk.set(data, 8);
  const crcInput = chunk.subarray(4, 8 + data.length);
  view.setUint32(8 + data.length, crc32(crcInput), false);
  return chunk;
}

function injectTextChunk(pngBytes: Uint8Array, keyword: string, text: string): Uint8Array {
  // Insert tEXt chunk right before the trailing IEND chunk (12 bytes)
  const iendOffset = pngBytes.length - 12;
  const textChunk = makeTextChunk(keyword, text);
  const out = new Uint8Array(pngBytes.length + textChunk.length);
  out.set(pngBytes.subarray(0, iendOffset), 0);
  out.set(textChunk, iendOffset);
  out.set(pngBytes.subarray(iendOffset), iendOffset + textChunk.length);
  return out;
}

export async function generateBusinessCardPng(
  profile: Profile,
  publicKeyHex: string,
  inviteCode: string
): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = 640;
  canvas.height = 360;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas 2D context unavailable");

  // Warm cream background
  ctx.fillStyle = "#FFF8F0";
  ctx.fillRect(0, 0, 640, 360);

  // Accent border
  ctx.strokeStyle = "#F59E0B";
  ctx.lineWidth = 6;
  ctx.strokeRect(12, 12, 616, 336);

  // Header badge
  ctx.fillStyle = "#F59E0B";
  ctx.font = "bold 20px sans-serif";
  ctx.fillText("MikanTea Party — Business Card", 36, 56);

  // Display name
  ctx.fillStyle = "#1F2937";
  ctx.font = "bold 34px sans-serif";
  ctx.fillText(profile.displayName || "Mikan User", 36, 125);

  // Bio
  ctx.fillStyle = "#4B5563";
  ctx.font = "18px sans-serif";
  const bio = (profile.bio || "").slice(0, 60);
  ctx.fillText(bio, 36, 165);

  // Public key snippet
  ctx.fillStyle = "#9CA3AF";
  ctx.font = "14px monospace";
  const pkShort = publicKeyHex.length > 24 ? `${publicKeyHex.slice(0, 12)}...${publicKeyHex.slice(-12)}` : publicKeyHex;
  ctx.fillText(`ID: ${pkShort}`, 36, 290);

  ctx.fillStyle = "#D97706";
  ctx.font = "13px sans-serif";
  ctx.fillText("Drop or load this PNG in MikanTea Party to add friend", 36, 320);

  const rawBlob = await new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob failed"))), "image/png");
  });
  const rawBytes = new Uint8Array(await rawBlob.arrayBuffer());
  const embedded = injectTextChunk(rawBytes, KEYWORD, inviteCode);
  return new Blob([embedded.buffer as ArrayBuffer], { type: "image/png" });
}

export async function extractInviteFromPng(file: File | Blob): Promise<string | null> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  // PNG signature is 8 bytes
  if (bytes.length < 8 || bytes[0] !== 0x89 || bytes[1] !== 0x50 || bytes[2] !== 0x4e || bytes[3] !== 0x47) {
    return null;
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const dec = new TextDecoder();
  let offset = 8;
  while (offset + 12 <= bytes.length) {
    const length = view.getUint32(offset, false);
    const type = dec.decode(bytes.subarray(offset + 4, offset + 8));
    const dataStart = offset + 8;
    const dataEnd = dataStart + length;
    if (dataEnd + 4 > bytes.length) break;
    if (type === "tEXt") {
      const data = bytes.subarray(dataStart, dataEnd);
      const nulIdx = data.indexOf(0);
      if (nulIdx > 0) {
        const kw = dec.decode(data.subarray(0, nulIdx));
        if (kw === KEYWORD) {
          return dec.decode(data.subarray(nulIdx + 1));
        }
      }
    }
    if (type === "IEND") break;
    offset = dataEnd + 4;
  }
  return null;
}
