import jsQR from "jsqr";
import QRCode from "qrcode";
import logoUrl from "../assets/app-icon.png";
import type { Profile } from "../types";

/** PNG tEXt keyword that holds the invite code inside a profile card image. */
const KEYWORD = "MikanTeaInvite";

/* ───────────── PNG tEXt embedding ───────────── */

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) c = CRC_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function makeTextChunk(keyword: string, text: string): Uint8Array {
  const enc = new TextEncoder();
  const kw = enc.encode(keyword);
  const body = enc.encode(text);
  const data = new Uint8Array(kw.length + 1 + body.length);
  data.set(kw, 0);
  data.set(body, kw.length + 1);

  const chunk = new Uint8Array(12 + data.length);
  const view = new DataView(chunk.buffer);
  view.setUint32(0, data.length, false);
  chunk.set(enc.encode("tEXt"), 4);
  chunk.set(data, 8);
  view.setUint32(8 + data.length, crc32(chunk.subarray(4, 8 + data.length)), false);
  return chunk;
}

function injectTextChunk(png: Uint8Array, keyword: string, text: string): Uint8Array {
  const iend = png.length - 12; // IEND chunk is always the last 12 bytes
  const chunk = makeTextChunk(keyword, text);
  const out = new Uint8Array(png.length + chunk.length);
  out.set(png.subarray(0, iend), 0);
  out.set(chunk, iend);
  out.set(png.subarray(iend), iend + chunk.length);
  return out;
}

/** Reads the invite code out of a profile card image (PNG tEXt chunk first, then QR code pixels). */
export async function extractInviteFromPng(file: Blob): Promise<string | null> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (bytes.length >= 8 && bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const dec = new TextDecoder();
    let offset = 8;
    while (offset + 12 <= bytes.length) {
      const length = view.getUint32(offset, false);
      const type = dec.decode(bytes.subarray(offset + 4, offset + 8));
      const start = offset + 8;
      const end = start + length;
      if (end + 4 > bytes.length) break;
      if (type === "tEXt") {
        const data = bytes.subarray(start, end);
        const nul = data.indexOf(0);
        if (nul > 0 && dec.decode(data.subarray(0, nul)) === KEYWORD) {
          return dec.decode(data.subarray(nul + 1)).trim();
        }
      }
      if (type === "IEND") break;
      offset = end + 4;
    }
  }

  // Fallback: decode QR code from image pixels (works even after SNS recompression strips metadata)
  const bmp = await createImageBitmap(file).catch(() => null);
  if (!bmp) return null;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = bmp.width;
    canvas.height = bmp.height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return null;
    ctx.drawImage(bmp, 0, 0);
    const imgData = ctx.getImageData(0, 0, bmp.width, bmp.height);
    const qr = jsQR(imgData.data, bmp.width, bmp.height);
    if (qr?.data && qr.data.startsWith("mikan1:")) {
      return qr.data.trim();
    }
    return null;
  } finally {
    bmp.close();
  }
}

/* ───────────── Card drawing ───────────── */

const W = 1200;
const H = 630;
const FONT = '"Yu Gothic UI", "Meiryo", "Hiragino Sans", "Noto Sans JP", "Segoe UI", sans-serif';

// Same palette as the in-app <Avatar> fallback so the card matches what friends see.
const TONES = ["#f4a259", "#5b8e7d", "#6c8ebf", "#b5838d", "#8e7dbe", "#d1745a"];

function toneFor(seed: string): string {
  let h = 0;
  for (let i = 0; i < seed.length; i++) h = (h * 31 + seed.charCodeAt(i)) >>> 0;
  return TONES[h % TONES.length];
}

function loadImage(src: string): Promise<HTMLImageElement | null> {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => resolve(null);
    img.src = src;
  });
}

function roundRect(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.closePath();
}

/** Greedy character-level wrap (works for Japanese, which has no spaces). */
function wrapLines(ctx: CanvasRenderingContext2D, text: string, maxWidth: number, maxLines: number): string[] {
  const lines: string[] = [];
  let line = "";
  for (const ch of Array.from(text.replace(/\r/g, ""))) {
    if (ch === "\n") {
      lines.push(line);
      line = "";
    } else if (ctx.measureText(line + ch).width > maxWidth) {
      lines.push(line);
      line = ch;
    } else {
      line += ch;
    }
    if (lines.length === maxLines) break;
  }
  if (lines.length < maxLines && line) lines.push(line);
  if (lines.length === maxLines && Array.from(text).length > lines.join("").length) {
    const last = lines[maxLines - 1];
    let trimmed = last;
    while (trimmed && ctx.measureText(trimmed + "…").width > maxWidth) trimmed = trimmed.slice(0, -1);
    lines[maxLines - 1] = trimmed + "…";
  }
  return lines;
}

export interface CardLabels {
  /** e.g. "プロフィールカード" */
  label: string;
  /** e.g. "MikanTea Party の「友だちを追加」で、この画像を読み込んでください" */
  footer: string;
}

/** Renders the profile card and embeds the invite code in it. Returns a PNG. */
export async function generateProfileCardPng(
  profile: Profile,
  seed: string,
  inviteCode: string,
  labels: CardLabels,
  qrCodeText?: string
): Promise<Blob> {
  await document.fonts?.ready;
  const canvas = document.createElement("canvas");
  canvas.width = W;
  canvas.height = H;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("canvas_unavailable");

  // Backdrop
  const bg = ctx.createLinearGradient(0, 0, W, H);
  bg.addColorStop(0, "#fff1dc");
  bg.addColorStop(1, "#ffd9a8");
  ctx.fillStyle = bg;
  ctx.fillRect(0, 0, W, H);

  // Card panel
  ctx.save();
  ctx.shadowColor = "rgba(120, 70, 10, 0.18)";
  ctx.shadowBlur = 36;
  ctx.shadowOffsetY = 10;
  ctx.fillStyle = "#ffffff";
  roundRect(ctx, 48, 48, W - 96, H - 96, 36);
  ctx.fill();
  ctx.restore();

  // Brand row
  const logo = await loadImage(logoUrl);
  if (logo) {
    ctx.save();
    roundRect(ctx, 96, 92, 56, 56, 14);
    ctx.clip();
    ctx.drawImage(logo, 96, 92, 56, 56);
    ctx.restore();
  }
  ctx.textBaseline = "middle";
  ctx.fillStyle = "#1f2937";
  ctx.font = `700 30px ${FONT}`;
  ctx.fillText("MikanTea Party", 170, 112);
  ctx.fillStyle = "#e08a1e";
  ctx.font = `600 24px ${FONT}`;
  ctx.textAlign = "right";
  ctx.fillText(labels.label, W - 96, 112);
  ctx.textAlign = "left";

  // Divider
  ctx.fillStyle = "#f3e4d0";
  ctx.fillRect(96, 168, W - 192, 2);

  // Avatar (photo, or initial on the same color the app uses)
  const AV = 200;
  const ax = 96;
  const ay = 206;
  const photo = profile.avatarDataUrl ? await loadImage(profile.avatarDataUrl) : null;
  ctx.save();
  ctx.beginPath();
  ctx.arc(ax + AV / 2, ay + AV / 2, AV / 2, 0, Math.PI * 2);
  ctx.clip();
  if (photo) {
    const s = Math.max(AV / photo.width, AV / photo.height);
    const dw = photo.width * s;
    const dh = photo.height * s;
    ctx.drawImage(photo, ax + (AV - dw) / 2, ay + (AV - dh) / 2, dw, dh);
  } else {
    ctx.fillStyle = toneFor(seed || profile.displayName);
    ctx.fillRect(ax, ay, AV, AV);
    ctx.fillStyle = "#ffffff";
    ctx.font = `700 96px ${FONT}`;
    ctx.textAlign = "center";
    ctx.fillText(Array.from(profile.displayName.trim())[0]?.toUpperCase() ?? "?", ax + AV / 2, ay + AV / 2 + 6);
    ctx.textAlign = "left";
  }
  ctx.restore();
  ctx.strokeStyle = "#f3e4d0";
  ctx.lineWidth = 4;
  ctx.beginPath();
  ctx.arc(ax + AV / 2, ay + AV / 2, AV / 2, 0, Math.PI * 2);
  ctx.stroke();

  // QR code on the right side (survives SNS recompression / metadata stripping)
  const QR_SIZE = 210;
  const qx = W - 96 - QR_SIZE;
  const qy = 200;
  const qrCanvas = document.createElement("canvas");
  await QRCode.toCanvas(qrCanvas, qrCodeText || inviteCode, {
    width: QR_SIZE,
    margin: 2,
    errorCorrectionLevel: "M",
    color: { dark: "#1f2937", light: "#ffffff" },
  });
  ctx.save();
  ctx.fillStyle = "#ffffff";
  roundRect(ctx, qx - 8, qy - 8, QR_SIZE + 16, QR_SIZE + 16, 16);
  ctx.fill();
  ctx.strokeStyle = "#f3e4d0";
  ctx.lineWidth = 2;
  ctx.stroke();
  ctx.drawImage(qrCanvas, qx, qy, QR_SIZE, QR_SIZE);
  ctx.restore();

  // Name (shrinks to fit) and bio
  const tx = ax + AV + 52;
  const tw = qx - 36 - tx;
  let size = 68;
  const name = profile.displayName.trim() || "—";
  do {
    ctx.font = `700 ${size}px ${FONT}`;
    size -= 2;
  } while (ctx.measureText(name).width > tw && size > 30);
  ctx.fillStyle = "#1f2937";
  ctx.fillText(name, tx, 252);

  let y = 252 + 56;
  const status = (profile.statusText ?? "").trim();
  if (status) {
    ctx.font = `600 32px ${FONT}`;
    ctx.fillStyle = "#e08a1e";
    const [line] = wrapLines(ctx, status, tw, 1);
    ctx.fillText(line, tx, y);
    y += 52;
  }

  const bio = (profile.bio ?? "").trim();
  if (bio) {
    ctx.font = `400 28px ${FONT}`;
    ctx.fillStyle = "#6b7280";
    wrapLines(ctx, bio, tw, status ? 2 : 3).forEach((l, i) => ctx.fillText(l, tx, y + 4 + i * 42));
  }

  // Footer instruction
  ctx.fillStyle = "#fff4e2";
  roundRect(ctx, 96, H - 176, W - 192, 64, 18);
  ctx.fill();
  ctx.fillStyle = "#b86a0c";
  ctx.font = `600 24px ${FONT}`;
  ctx.textAlign = "center";
  ctx.fillText(labels.footer, W / 2, H - 144);
  ctx.textAlign = "left";

  const raw = await new Promise<Blob>((resolve, reject) =>
    canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("toBlob_failed"))), "image/png")
  );
  const embedded = injectTextChunk(new Uint8Array(await raw.arrayBuffer()), KEYWORD, inviteCode);
  return new Blob([embedded.buffer as ArrayBuffer], { type: "image/png" });
}
