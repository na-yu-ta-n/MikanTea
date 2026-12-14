import { useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { api, errCode } from "../api";
import type { Dict, Locale } from "../i18n";
import type { NatDiagnosis } from "../types";
import { Button, Icon, Modal, inputClass } from "./ui";

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="space-y-3">
      <h3 className="text-xs font-bold uppercase tracking-wide text-muted">{title}</h3>
      <div className="space-y-3 rounded-2xl bg-subtle/60 p-4">{children}</div>
    </section>
  );
}

const DEFAULT_RELAYS = [
  "wss://relay.damus.io",
  "wss://nos.lol",
  "wss://relay.primal.net",
];

export default function SettingsDialog({
  t,
  locale,
  onLocale,
  selfPk,
  savedPort,
  activePort,
  onApplyPort,
  savedForwardedPort,
  onApplyForwardedPort,
  relays,
  onSaveRelays,
  onToast,
  onClose,
}: {
  t: Dict;
  locale: Locale;
  onLocale: (l: Locale) => void;
  selfPk: string;
  savedPort: number | null;
  activePort: number | null;
  /** Resolves to an error message, or null on success. */
  onApplyPort: (port: number | null) => Promise<string | null>;
  savedForwardedPort: number | null;
  onApplyForwardedPort: (port: number | null) => Promise<string | null>;
  relays: string[];
  onSaveRelays: (next: string[]) => Promise<void>;
  onToast: (msg: string) => void;
  onClose: () => void;
}) {
  // Network
  const [portMode, setPortMode] = useState<"auto" | "custom">(savedPort ? "custom" : "auto");
  const [portText, setPortText] = useState(savedPort ? String(savedPort) : "");
  const [portError, setPortError] = useState<string | null>(null);
  const [forwardedMode, setForwardedMode] = useState<"off" | "on">(savedForwardedPort ? "on" : "off");
  const [forwardedText, setForwardedText] = useState(savedForwardedPort ? String(savedForwardedPort) : "");
  const [forwardedError, setForwardedError] = useState<string | null>(null);
  const [syncLocalPort, setSyncLocalPort] = useState(true);
  const [nat, setNat] = useState<NatDiagnosis | null>(null);
  const [diagnosing, setDiagnosing] = useState(false);
  const [relayInput, setRelayInput] = useState("");
  const [updateStatus, setUpdateStatus] = useState<string | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);

  const checkForUpdates = async () => {
    setCheckingUpdate(true);
    setUpdateStatus(null);
    try {
      const res = await fetch("https://api.github.com/repos/na-yu-ta-n/MikanTea/releases/latest", {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!res.ok) {
        setUpdateStatus(locale === "ja" ? `確認に失敗しました (HTTP ${res.status})` : `Check failed (HTTP ${res.status})`);
        return;
      }
      const data = (await res.json()) as { tag_name?: string; html_url?: string };
      const latest = (data.tag_name ?? "").replace(/^v/i, "");
      if (!latest) {
        setUpdateStatus(locale === "ja" ? "リリース情報を取得できませんでした" : "No release info found");
        return;
      }
      if (latest === "1.0.10") {
        setUpdateStatus(locale === "ja" ? `最新バージョン (v1.0.10) です` : `Up to date (v1.0.10)`);
      } else {
        setUpdateStatus(
          locale === "ja"
            ? `最新リリース: ${data.tag_name}（現在 v1.0.10）`
            : `Latest release: ${data.tag_name} (current v1.0.10)`
        );
      }
    } catch {
      setUpdateStatus(locale === "ja" ? "GitHub へ接続できませんでした" : "Could not reach GitHub");
    } finally {
      setCheckingUpdate(false);
    }
  };

  // Security
  const [phrase, setPhrase] = useState<string | null>(null);
  const [backupPw, setBackupPw] = useState("");
  const [backupError, setBackupError] = useState<string | null>(null);

  const applyPort = async () => {
    setPortError(null);
    let port: number | null = null;
    if (portMode === "custom") {
      const n = Number(portText);
      if (!Number.isInteger(n) || n < 1 || n > 65535) {
        setPortError(t.settings.portInvalid);
        return;
      }
      port = n;
    }
    const err = await onApplyPort(port);
    if (err) setPortError(err);
    else onToast(t.settings.portApplied);
  };

  const applyForwardedPort = async () => {
    setForwardedError(null);
    let port: number | null = null;
    if (forwardedMode === "on") {
      const n = Number(forwardedText);
      if (!Number.isInteger(n) || n < 1 || n > 65535) {
        setForwardedError(t.settings.forwardedPortInvalid);
        return;
      }
      port = n;
    }
    const err = await onApplyForwardedPort(port);
    if (err) {
      setForwardedError(err);
      return;
    }
    if (port !== null && syncLocalPort) {
      const localErr = await onApplyPort(port);
      if (localErr) {
        setForwardedError(localErr);
        return;
      }
      setPortMode("custom");
      setPortText(String(port));
    }
    onToast(t.settings.forwardedPortApplied);
  };

  const diagnose = async () => {
    setDiagnosing(true);
    setNat(null);
    try {
      setNat(await api.diagnose());
    } catch {
      setNat({ nat_type: "Unknown", mapped_addrs: [], can_direct_p2p: false });
    } finally {
      setDiagnosing(false);
    }
  };

  const togglePhrase = async () => {
    if (phrase) return setPhrase(null);
    try {
      setPhrase(await api.revealRecoveryPhrase());
    } catch {
      onToast(t.common.genericError);
    }
  };

  const addRelay = async () => {
    const url = relayInput.trim();
    if (!url.startsWith("wss://") && !url.startsWith("ws://")) return;
    if (relays.includes(url)) {
      setRelayInput("");
      return;
    }
    await onSaveRelays([...relays, url]);
    setRelayInput("");
    onToast(t.settings.relaysSaved);
  };

  const removeRelay = async (url: string) => {
    await onSaveRelays(relays.filter((r) => r !== url));
    onToast(t.settings.relaysSaved);
  };

  const resetRelays = async () => {
    await onSaveRelays(DEFAULT_RELAYS);
    onToast(t.settings.relaysSaved);
  };

  const createBackup = async () => {
    setBackupError(null);
    if (backupPw.length < 8) return setBackupError(t.settings.backupWeak);
    const dest = await save({
      defaultPath: "MikanTeaParty.mikanbackup",
      filters: [{ name: "MikanTeaParty backup", extensions: ["mikanbackup"] }],
    });
    if (!dest) return;
    try {
      await api.exportBackup(backupPw, dest);
      setBackupPw("");
      onToast(t.settings.backupDone);
    } catch (e) {
      setBackupError(errCode(e) === "weak_password" ? t.settings.backupWeak : t.common.genericError);
    }
  };

  return (
    <Modal title={t.settings.title} onClose={onClose} width="max-w-lg">
      <div className="space-y-6">
        <Section title={t.settings.general}>
          <div className="text-sm font-semibold">{t.settings.language}</div>
          <div className="grid grid-cols-2 gap-1 rounded-xl bg-subtle p-1">
            {(["ja", "en"] as Locale[]).map((l) => (
              <button
                key={l}
                onClick={() => onLocale(l)}
                className={`rounded-lg py-2 text-sm font-semibold transition ${
                  locale === l ? "bg-surface shadow-card" : "text-muted hover:text-ink"
                }`}
              >
                {l === "ja" ? "日本語" : "English"}
              </button>
            ))}
          </div>
        </Section>

        <Section title={t.settings.network}>
          <div className="text-sm font-semibold">{t.settings.portTitle}</div>
          <p className="text-xs leading-relaxed text-muted">{t.settings.portBody}</p>
          <div className="grid grid-cols-2 gap-1 rounded-xl bg-subtle p-1">
            {(["auto", "custom"] as const).map((m) => (
              <button
                key={m}
                onClick={() => {
                  setPortMode(m);
                  setPortError(null);
                }}
                className={`rounded-lg py-2 text-sm font-semibold transition ${
                  portMode === m ? "bg-surface shadow-card" : "text-muted hover:text-ink"
                }`}
              >
                {m === "auto" ? t.settings.portAuto : t.settings.portCustom}
              </button>
            ))}
          </div>
          <div className="flex gap-2">
            {portMode === "custom" && (
              <input
                className={inputClass}
                inputMode="numeric"
                value={portText}
                placeholder={t.settings.portPlaceholder}
                onChange={(e) => setPortText(e.target.value.replace(/\D/g, "").slice(0, 5))}
              />
            )}
            <Button variant="primary" onClick={() => void applyPort()}>
              {t.settings.portApply}
            </Button>
          </div>
          {portError && <p className="text-xs text-danger">{portError}</p>}
          {activePort && <p className="text-xs text-muted">{t.settings.portCurrent(activePort)}</p>}

          <div className="space-y-2 border-t border-line pt-3">
            <div className="text-sm font-semibold">{t.settings.forwardedPortTitle}</div>
            <p className="text-xs leading-relaxed text-muted">{t.settings.forwardedPortBody}</p>
            <div className="grid grid-cols-2 gap-1 rounded-xl bg-subtle p-1">
              {(["off", "on"] as const).map((m) => (
                <button
                  key={m}
                  onClick={() => {
                    setForwardedMode(m);
                    setForwardedError(null);
                  }}
                  className={`rounded-lg py-2 text-sm font-semibold transition ${
                    forwardedMode === m ? "bg-surface shadow-card" : "text-muted hover:text-ink"
                  }`}
                >
                  {m === "off" ? t.settings.forwardedPortOff : t.settings.forwardedPortOn}
                </button>
              ))}
            </div>
            <div className="flex gap-2">
              {forwardedMode === "on" && (
                <input
                  className={inputClass}
                  inputMode="numeric"
                  value={forwardedText}
                  placeholder={t.settings.forwardedPortPlaceholder}
                  onChange={(e) => setForwardedText(e.target.value.replace(/\D/g, "").slice(0, 5))}
                />
              )}
              <Button variant="primary" onClick={() => void applyForwardedPort()}>
                {t.settings.portApply}
              </Button>
            </div>
            {forwardedMode === "on" && (
              <label className="flex items-center gap-2 text-xs text-muted select-none cursor-pointer">
                <input
                  type="checkbox"
                  checked={syncLocalPort}
                  onChange={(e) => setSyncLocalPort(e.target.checked)}
                  className="rounded border-line"
                />
                <span>
                  {locale === "ja"
                    ? "ローカル待ち受けUDPポートも同じ番号に合わせる"
                    : "Also bind local listening UDP port to the same number"}
                </span>
              </label>
            )}
            {forwardedError && <p className="text-xs text-danger">{forwardedError}</p>}
          </div>

          <div className="border-t border-line pt-3">
            <Button variant="secondary" disabled={diagnosing} onClick={() => void diagnose()}>
              {diagnosing ? t.settings.diagnosing : t.settings.diagnose}
            </Button>
            {nat && (
              <div className="mt-3 space-y-2 rounded-xl bg-surface p-3 text-xs leading-relaxed">
                <div>
                  <div className="font-semibold">
                    {locale === "ja" ? "1. STUN / NAT 診断" : "1. STUN / NAT Check"} ({nat.nat_type})
                  </div>
                  <p className="mt-0.5 text-muted">
                    {t.settings.natResult[nat.nat_type] ?? t.settings.natResult.Unknown}
                  </p>
                  <p className="mt-0.5 font-mono text-[11px] text-muted">
                    {locale === "ja" ? "外部アドレス: " : "External: "}
                    {nat.mapped_addrs.length > 0 ? nat.mapped_addrs.join(", ") : "-"}
                  </p>
                  <p className="mt-0.5 font-mono text-[10px] text-muted/80">
                    {locale === "ja" ? "使用STUN: " : "STUN: "}
                    stun.l.google.com:19302, stun1.l.google.com:19302, stun2.l.google.com:19302, stun.cloudflare.com:3478, stun.nextcloud.com:443
                  </p>
                </div>
                {nat.relays && (
                  <div className="border-t border-line pt-2">
                    <div className="font-semibold">
                      {locale === "ja" ? "2. Nostr リレー接続テスト" : "2. Nostr Relay Check"}
                    </div>
                    <ul className="mt-1 space-y-1">
                      {nat.relays.map((r) => (
                        <li key={r.url} className="flex items-center justify-between gap-2 font-mono text-[11px]">
                          <span className="truncate">{r.url}</span>
                          <span className={r.ok ? "text-emerald-600 font-semibold" : "text-danger font-semibold"}>
                            {r.ok ? "OK" : `NG${r.error ? ` (${r.error})` : ""}`}
                          </span>
                        </li>
                      ))}
                    </ul>
                  </div>
                )}
              </div>
            )}
          </div>

          <div className="space-y-2 border-t border-line pt-3">
            <div className="flex items-center justify-between">
              <span className="text-sm font-semibold">{t.settings.relaysTitle}</span>
              <button
                onClick={() => void resetRelays()}
                className="text-xs font-semibold text-accent hover:underline"
              >
                {t.settings.relaysReset}
              </button>
            </div>
            <p className="text-xs leading-relaxed text-muted">{t.settings.relaysBody}</p>
            {relays.length === 0 ? (
              <p className="rounded-xl bg-surface p-2.5 text-xs text-muted">{t.settings.relaysEmptyNote}</p>
            ) : (
              <ul className="space-y-1.5">
                {relays.map((r) => (
                  <li
                    key={r}
                    className="flex items-center justify-between gap-2 rounded-xl bg-surface px-3 py-1.5 text-xs"
                  >
                    <span className="selectable truncate font-mono">{r}</span>
                    <button
                      onClick={() => void removeRelay(r)}
                      aria-label={`remove ${r}`}
                      className="text-muted hover:text-danger"
                    >
                      <Icon name="x" size={14} />
                    </button>
                  </li>
                ))}
              </ul>
            )}
            <div className="flex gap-2">
              <input
                className={inputClass}
                value={relayInput}
                placeholder={t.settings.relaysPlaceholder}
                onChange={(e) => setRelayInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addRelay();
                }}
              />
              <Button
                variant="secondary"
                className="shrink-0"
                disabled={!relayInput.trim().startsWith("ws://") && !relayInput.trim().startsWith("wss://")}
                onClick={() => void addRelay()}
              >
                {t.settings.relaysAdd}
              </Button>
            </div>
          </div>
        </Section>

        <Section title={t.settings.security}>
          <Button variant="secondary" onClick={() => void togglePhrase()}>
            <Icon name="eye" size={16} />
            {phrase ? t.settings.hidePhrase : t.settings.showPhrase}
          </Button>
          {phrase && (
            <div className="space-y-2">
              <p className="text-xs text-warn">{t.settings.phraseWarning}</p>
              <ol className="selectable grid grid-cols-3 gap-2">
                {phrase.split(" ").map((w, i) => (
                  <li key={i} className="flex items-baseline gap-2 rounded-xl bg-surface px-3 py-2 text-sm">
                    <span className="w-4 text-right text-[11px] text-muted">{i + 1}</span>
                    <span className="font-semibold">{w}</span>
                  </li>
                ))}
              </ol>
            </div>
          )}

          <div className="space-y-2 border-t border-line pt-3">
            <div className="text-sm font-semibold">{t.settings.backupTitle}</div>
            <p className="text-xs text-muted">{t.settings.backupBody}</p>
            <div className="flex gap-2">
              <input
                type="password"
                className={inputClass}
                value={backupPw}
                placeholder={t.settings.backupPassword}
                onChange={(e) => setBackupPw(e.target.value)}
              />
              <Button variant="secondary" className="shrink-0" onClick={() => void createBackup()}>
                {t.settings.backupCreate}
              </Button>
            </div>
            {backupError && <p className="text-xs text-danger">{backupError}</p>}
          </div>
        </Section>

        <Section title={t.settings.about}>
          <p className="text-xs leading-relaxed text-muted">{t.settings.aboutBody}</p>
          <details className="text-xs">
            <summary className="cursor-pointer font-semibold text-muted">{t.settings.advanced}</summary>
            <div className="mt-2 space-y-1">
              <div className="text-muted">{t.settings.publicKey}</div>
              <div className="selectable break-all rounded-lg bg-surface p-2 font-mono text-[11px]">{selfPk}</div>
            </div>
          </details>
        </Section>
        <Section title={locale === "ja" ? "アプリ情報・更新" : "App & Updates"}>
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs text-muted">MikanTea Party v1.0.10</span>
            <Button variant="secondary" disabled={checkingUpdate} onClick={() => void checkForUpdates()}>
              {checkingUpdate
                ? locale === "ja"
                  ? "確認中…"
                  : "Checking…"
                : locale === "ja"
                  ? "更新を確認する"
                  : "Check for updates"}
            </Button>
          </div>
          {updateStatus && <p className="text-xs text-muted">{updateStatus}</p>}
        </Section>
      </div>
    </Modal>
  );
}
