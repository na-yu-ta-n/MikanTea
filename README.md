# 🍊 MikanTeaParty

**Serverless 1-on-1 P2P Chat & Large File Direct Transfer Client**
（外部サーバー・外部ストレージを一切経由しない 1対1 P2P チャット＆大容量ファイル直接転送クライアント）

[English](#english) | [日本語](#日本語)

---

<a id="english"></a>
## English

### Overview
MikanTeaParty connects two peers directly via **QUIC (TLS 1.3 + Ed25519 mutual authentication)** without any central relay or file storage server.
- **Zero-Server & Trustless:** Discovery uses LAN mDNS (`mdns-sd`), public STUN (`stun.l.google.com:19302`, `stun.cloudflare.com:3478`, etc.), UPnP (`igd-next`), IPv6, and ephemeral encrypted Nostr relay signaling (customizable / self-hostable).
- **Two-Phase Consent (No Remote Access):** Only files or folders explicitly chosen by the sender via the OS file picker are read. Not a single byte of payload is transmitted until the receiver clicks **Accept & Save** and chooses a destination folder.
- **On-the-Fly Folder Streaming:** Folders are streamed as uncompressed TAR in memory (`tar` + `tokio::io::duplex`) without creating temporary ZIP files on disk, verified per-chunk and end-to-end with **BLAKE3**.
- **Encrypted Local Storage:** Your Ed25519 recovery seed and SQLite Data Encryption Key (DEK) are stored exclusively in the OS keychain (`keyring`). Chat history and contacts are encrypted with `ChaCha20-Poly1305` before being written to SQLite.

### Terms of Use & Disclaimer
By using MikanTeaParty, you agree to the same rules presented in the first-run onboarding tutorial:
1. **Direct Peer-to-Peer:** Messages and files are encrypted and sent directly between devices. Operators cannot view or store your data.
2. **Explicit Consent:** Peers cannot browse your local folders. Nothing is sent until the receiver explicitly accepts.
3. **Lawful Use & Self-Responsibility:** Transmitting copyrighted material without authorization, illegal content, or malware is strictly prohibited. Use this software lawfully at your own responsibility.

### Security Audit Guide
MikanTeaParty is designed to be compact and easy to audit. All sensitive logic lives under `src-tauri/src/` with strict module boundaries (no local HTTP server; frontend communicates only via Tauri IPC):
- `src-tauri/src/core_crypto/mod.rs`: Ed25519 identity, BIP-39 12-word recovery, X25519 shared secret derivation, 4-emoji safety numbers, Argon2id + ChaCha20-Poly1305 key backup.
- `src-tauri/src/core_p2p/mod.rs`: QUIC endpoint (`quinn`), STUN NAT diagnostics, UPnP, mDNS LAN discovery, UDP hole punching, Ed25519 challenge-response mutual auth.
- `src-tauri/src/core_signaling/mod.rs`: Ed25519-signed `mikan1:` invite tickets and NIP-01 ephemeral Nostr signaling.
- `src-tauri/src/core_transfer/mod.rs`: 2-phase `OFFER -> ACCEPT/REJECT` protocol, on-the-fly TAR streaming, BLAKE3 verification, dangerous/double-extension detection, `WakeLockGuard`.
- `src-tauri/src/storage/mod.rs`: OS keychain (`keyring`) integration, `ChaCha20-Poly1305` SQLite encryption, path traversal sanitization (`sanitize_relative_path`).
- `src-tauri/src/ipc/mod.rs`: Tauri IPC command boundary.

### Unsigned Binary Warnings & Self-Build Instructions
Pre-built release binaries are **not code-signed** with a commercial EV/Apple Developer certificate, so your OS may show a warning:
- **Windows SmartScreen:** Click **"More info"** → **"Run anyway"**.
- **macOS Gatekeeper:** Right-click the `.app` → **"Open"**, or run `xattr -cr /Applications/MikanTeaParty.app`.

#### Self-Build from Source
Prerequisites: **Rust (stable)**, **Node.js 20+**, **pnpm**, and Tauri v2 system dependencies.
```bash
pnpm install
pnpm build
pnpm dlx @tauri-apps/cli build
```

### License
Licensed under **GNU Affero General Public License v3.0 only (`AGPL-3.0-only`)**. See [LICENSE](LICENSE).
THIS SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND.

---

<a id="日本語"></a>
## 日本語

### 概要
MikanTeaParty は、運営サーバーや外部ストレージを一切経由せず、**QUIC（TLS 1.3 + Ed25519 相互認証）** で 1対1 の端末間を直接つなぐチャット＆大容量ファイル転送クライアントです。
- **ゼロサーバー＆トラストレス:** 同一LAN（`mdns-sd`）、パブリックSTUN（Google / Cloudflare 等）、UPnP（`igd-next`）、IPv6、および暗号化 Nostr エフェメラルシグナリング（セルフホストリレー対応）で接続します。
- **2段階承諾（非遠隔操作）:** 送信側が OS 標準ピッカーで明示的に選択したファイル/フォルダのみを対象とし、受信側が **「承認して保存」** を押して保存先を指定するまで本体データは 1 バイトも送信されません。
- **オンザフライ TAR フォルダ転送:** 一時 ZIP ファイルを作らずメモリ上で無圧縮 TAR ストリームを生成・展開し、**BLAKE3** でチャンク単位および全体の完全性を検証します。
- **暗号化ローカル保存:** Ed25519 リカバリーシードと SQLite データ暗号化鍵（DEK）は OS 標準キーチェーン（`keyring`）のみに保存され、チャット履歴と連絡先は `ChaCha20-Poly1305` で暗号化して SQLite に格納されます。

### 利用ルール（免責事項）
本アプリのご利用にあたっては、初回起動チュートリアルと同一の以下 3 点に同意いただく必要があります：
1. **サーバー非経由の理解:** 通信とファイルは端末間で直接暗号化送信され、開発者・運営は中身を閲覧・保存できません。
2. **許可制の原則:** 自身が選択したファイル以外は相手に見られず、相手が承認するまで送信されません。
3. **合法的利用と自己責任:** 著作権侵害データ、違法コンテンツ、マルウェア等の送信は禁止です。法令を遵守し、自己の責任においてご利用ください。

### セキュリティ監査ガイド
バックドアや無断フォルダスキャンがないことを確認したい場合は、`src-tauri/src/` 配下の各コアモジュールを直接ご確認ください（ローカル HTTP サーバーは立てず、Tauri IPC のみで通信します）：
- `src-tauri/src/core_crypto/mod.rs`: Ed25519 鍵生成・BIP-39 復元・X25519 共有鍵・4絵文字安全番号・暗号化バックアップ
- `src-tauri/src/core_p2p/mod.rs`: QUIC（`quinn`）・STUN NAT 診断・UPnP・mDNS・UDP ホールパンチング・Ed25519 相互認証
- `src-tauri/src/core_signaling/mod.rs`: Ed25519 署名付き招待コード（`mikan1:`）・NIP-01 Nostr エフェメラルシグナリング
- `src-tauri/src/core_transfer/mod.rs`: 2段階承諾プロトコル・オンザフライ TAR・BLAKE3 検証・危険/二重拡張子検知・スリープ抑制
- `src-tauri/src/storage/mod.rs`: OS キーチェーン連携・SQLite アプリ層暗号化・パストラバーサル防御
- `src-tauri/src/ipc/mod.rs`: フロントエンドとの Tauri IPC 境界

### 署名なしバイナリの警告回避とセルフビルド手順
配布バイナリには商用コード署名が付与されていないため、OS の保護機能が警告を表示する場合があります：
- **Windows SmartScreen:** 「詳細情報」→「実行」をクリックしてください。
- **macOS Gatekeeper:** アプリを右クリック →「開く」、または `xattr -cr /Applications/MikanTeaParty.app` を実行してください。

#### ソースコードからのセルフビルド手順
必要環境: **Rust (stable)**、**Node.js 20+**、**pnpm**、および Tauri v2 ビルド要件
```bash
pnpm install
pnpm build
pnpm dlx @tauri-apps/cli build
```

### ライセンス・免責事項
本ソフトウェアは **GNU Affero General Public License v3.0 only (`AGPL-3.0-only`)** のもとで公開されています。詳細は [LICENSE](LICENSE) をご覧ください。
本ソフトウェアは無保証（"AS IS"）で提供され、利用によって生じたいかなる損害についても開発者は責任を負いません。
