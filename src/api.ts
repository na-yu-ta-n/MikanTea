import { invoke } from "@tauri-apps/api/core";
import type {
  Bootstrap,
  ChatRecord,
  Contact,
  NatDiagnosis,
  Profile,
  TransferOfferDto,
} from "./types";

/** Typed wrappers around every backend command. The UI talks to Rust only through here. */
export const api = {
  bootstrap: () => invoke<Bootstrap>("get_bootstrap"),
  saveSetting: (key: "locale" | "udp_port" | "forwarded_port", value: string) =>
    invoke<void>("save_setting", { key, value }),
  saveNostrRelays: (relays: string[]) =>
    invoke<string[]>("save_nostr_relays", { relays }),
  saveProfile: (profile: Profile) => invoke<void>("save_profile", { profile }),

  generateIdentity: () =>
    invoke<{ publicKeyHex: string; mnemonic: string }>("generate_identity"),
  restoreIdentity: (phrase: string) => invoke<string>("restore_identity", { phrase }),
  revealRecoveryPhrase: () => invoke<string>("reveal_recovery_phrase"),
  exportBackup: (password: string, destPath: string) =>
    invoke<void>("export_encrypted_backup", { password, destPath }),
  importBackup: (srcPath: string, password: string) =>
    invoke<string>("import_encrypted_backup", { srcPath, password }),

  createInvite: (profile: Profile, compact = false) =>
    invoke<string>("create_invite_ticket", { profile, compact }),
  addContact: (raw: string) => invoke<Contact>("add_contact_from_code", { raw }),
  setNickname: (pk: string, nickname: string | null) =>
    invoke<void>("set_contact_nickname", { pk, nickname }),
  deleteContact: (pk: string) => invoke<void>("delete_contact", { pk }),
  safetyEmojis: (mine: string, theirs: string) =>
    invoke<string[]>("get_safety_emojis", { pkAHex: mine, pkBHex: theirs }),

  listMessages: (pk: string) => invoke<ChatRecord[]>("list_messages", { pk }),
  saveMessage: (msg: ChatRecord) => invoke<void>("save_chat_record", { msg }),
  clearMessages: (peerPkHex: string) => invoke<void>("clear_chat_records", { peerPkHex }),
  getOnlinePeers: () => invoke<string[]>("get_online_peers"),
  sendChatMessage: (peerPkHex: string, text: string) =>
    invoke<ChatRecord>("send_chat_message", { peerPkHex, text }),

  prepareOffer: (filePath: string) =>
    invoke<TransferOfferDto>("prepare_file_offer", { filePath }),
  readCardFileBytes: (path: string) => invoke<number[]>("read_card_file_bytes", { path }),
  sendFileOffer: (peerPkHex: string, filePath: string) =>
    invoke<ChatRecord>("send_file_offer", { peerPkHex, filePath }),
  sendFilesBundleOffer: (peerPkHex: string, filePaths: string[]) =>
    invoke<ChatRecord>("send_files_bundle_offer", { peerPkHex, filePaths }),
  acceptFileTransfer: (transferId: string, destDir: string) =>
    invoke<void>("accept_file_transfer", { transferId, destDir }),
  rejectFileTransfer: (transferId: string) =>
    invoke<void>("reject_file_transfer", { transferId }),
  consumeE2eDialogPath: () => invoke<string | null>("consume_e2e_dialog_path"),
  hasSpace: (destDir: string, requiredBytes: number) =>
    invoke<boolean>("check_receive_space", { destDir, requiredBytes }),

  diagnose: () => invoke<NatDiagnosis>("diagnose_network"),
  startNode: (publicKeyHex: string, udpPort: number | null, forwardedPort: number | null = null) =>
    invoke<number>("start_p2p_node", { publicKeyHex, udpPort, forwardedPort }),
};

/** Backend errors arrive as plain strings (short codes such as "invalid_code"). */
export const errCode = (e: unknown): string =>
  typeof e === "string" ? e : e instanceof Error ? e.message : "unknown";
