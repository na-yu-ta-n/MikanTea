import type { Locale } from "./i18n";

export type { Locale };

export interface Profile {
  displayName: string;
  avatarDataUrl: string | null;
  statusText: string;
  bio: string;
}

export interface Contact {
  publicKeyHex: string;
  nickname: string | null;
  displayName: string;
  avatarDataUrl: string | null;
  statusText: string;
  bio: string;
  addrs?: string[];
  addedAt: number;
}

export interface Bootstrap {
  publicKeyHex: string | null;
  profile: Profile | null;
  locale: string | null;
  udpPort: number | null;
  forwardedPort: number | null;
  nostrRelays: string[];
  contacts: Contact[];
}

export interface ChatRecord {
  id: string;
  peerPkHex: string;
  senderIsSelf: boolean;
  kind: "text" | "file" | "system";
  body: string;
  status?: "sending" | "sent" | "received";
  timestamp: number;
}

/** Stored as JSON in `ChatRecord.body` when `kind === "file"`. */
export interface FileCardData {
  transferId: string;
  name: string;
  totalBytes: number;
  fileCount: number;
  isFolder: boolean;
  dangerous: boolean;
  doubleExt: boolean;
  blake3Hex?: string;
  status: "queued" | "offered" | "pending" | "transferring" | "completed" | "rejected" | "failed";
  progress?: number;
  savedPath?: string | null;
  error?: string | null;
}

export interface TransferOfferDto {
  transfer_id: number[];
  kind: "SingleFile" | "DirectoryTar";
  display_name: string;
  total_bytes: number;
  file_count: number;
  extensions: string[];
  has_dangerous_extension: boolean;
  has_double_extension: boolean;
}

export interface NatDiagnosis {
  nat_type: string;
  mapped_addrs: string[];
  can_direct_p2p: boolean;
  relays?: { url: string; ok: boolean; error?: string | null }[];
}

export const contactName = (c: Contact): string => c.nickname?.trim() || c.displayName;
