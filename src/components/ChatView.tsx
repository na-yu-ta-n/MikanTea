import { useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../api";
import { formatBytes, formatTime } from "../format";
import type { Dict } from "../i18n";
import { ChatRecord, Contact, FileCardData, contactName } from "../types";
import { Avatar, Icon } from "./ui";

interface Props {
  t: Dict;
  locale: string;
  contact: Contact;
  isOnline: boolean;
  diagReason?: string | null;
  messages: ChatRecord[];
  onSendText: (text: string) => void;
  onSendPaths: (paths: string[]) => void;
  onFileDecision: (
    msg: ChatRecord,
    status: "accepted" | "rejected",
    destDir?: string
  ) => Promise<string | null>;
  onOpenProfile: () => void;
}

function parseCard(body: string): FileCardData | null {
  try {
    return JSON.parse(body) as FileCardData;
  } catch {
    return null;
  }
}

export default function ChatView({
  t,
  locale,
  contact,
  isOnline,
  diagReason,
  messages,
  onSendText,
  onSendPaths,
  onFileDecision,
  onOpenProfile,
}: Props) {
  const [text, setText] = useState("");
  const [menuOpen, setMenuOpen] = useState(false);
  const [dragging, setDragging] = useState(false);
  const endRef = useRef<HTMLDivElement>(null);
  const sendPathsRef = useRef(onSendPaths);
  sendPathsRef.current = onSendPaths;

  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
  }, [messages.length, contact.publicKeyHex]);

  // Drag & drop: only paths the user explicitly drops are ever read.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    getCurrentWebview()
      .onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "enter" || p.type === "over") setDragging(true);
        else if (p.type === "leave") setDragging(false);
        else if (p.type === "drop") {
          setDragging(false);
          if (p.paths.length) sendPathsRef.current(p.paths);
        }
      })
      .then((fn) => (cancelled ? fn() : (unlisten = fn)))
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const submit = () => {
    const v = text.trim();
    if (!v) return;
    onSendText(v);
    setText("");
  };

  const pick = async (directory: boolean) => {
    setMenuOpen(false);
    const e2ePath = await api.consumeE2eDialogPath().catch(() => null);
    if (e2ePath) {
      onSendPaths([e2ePath]);
      return;
    }
    const sel = await open({ multiple: !directory, directory });
    if (!sel) return;
    onSendPaths(Array.isArray(sel) ? sel : [sel]);
  };

  return (
    <section className="relative flex min-w-0 flex-1 flex-col bg-bg">
      <header className="flex items-center gap-3 border-b border-line bg-surface px-5 py-3">
        <button
          onClick={onOpenProfile}
          title={t.chat.viewProfile}
          className="flex min-w-0 items-center gap-3 rounded-xl py-0.5 pr-3 text-left transition hover:opacity-80"
        >
          <Avatar src={contact.avatarDataUrl} name={contactName(contact)} seed={contact.publicKeyHex} size={40} />
          <div className="min-w-0">
            <div className="truncate text-sm font-bold">{contactName(contact)}</div>
            <div className="flex items-center gap-1.5 text-xs text-muted">
              <span className={`h-2 w-2 rounded-full ${isOnline ? "bg-success" : "bg-muted/50"}`} />
              {isOnline ? t.chat.online : t.chat.offline}
              {contact.statusText && <span className="truncate">· {contact.statusText}</span>}
            </div>
          </div>
        </button>
      </header>

      {!isOnline && (
        <div
          className={`px-5 py-2 text-center text-xs leading-relaxed ${
            diagReason ? "bg-warn-soft font-medium text-warn" : "bg-subtle/70 text-muted"
          }`}
        >
          {diagReason === "udp_blocked"
            ? t.chat.diagUdpBlocked
            : diagReason === "both_symmetric"
            ? t.chat.diagBothSymmetric
            : diagReason === "peer_udp_blocked"
            ? t.chat.diagPeerUdpBlocked
            : t.chat.notConnected}
        </div>
      )}

      <div className="selectable flex-1 space-y-2 overflow-y-auto px-6 py-5">
        {messages.map((m) => {
          if (m.kind === "system") {
            return (
              <div key={m.id} className="py-1 text-center text-xs text-muted">
                {m.body}
              </div>
            );
          }
          const mine = m.senderIsSelf;
          const card = m.kind === "file" ? parseCard(m.body) : null;
          return (
            <div key={m.id} className={`flex flex-col ${mine ? "items-end" : "items-start"}`}>
              {card ? (
                <FileCard
                  t={t}
                  card={card}
                  mine={mine}
                  onDecision={(s, dest) => onFileDecision(m, s, dest)}
                />
              ) : (
                <div
                  className={`max-w-[70%] whitespace-pre-wrap break-words rounded-2xl px-4 py-2.5 text-sm leading-relaxed ${
                    mine
                      ? "rounded-br-md bg-accent text-accent-fg"
                      : "rounded-bl-md bg-surface shadow-card"
                  }`}
                >
                  {m.body}
                </div>
              )}
              <div className="mt-1 flex items-center gap-1 px-1 text-[11px] text-muted">
                {mine && m.kind === "text" && (
                  <span
                    title={m.status === "sent" ? t.chat.sent : t.chat.queued}
                    aria-label={m.status === "sent" ? t.chat.sent : t.chat.queued}
                    className={m.status === "sent" ? "text-success" : ""}
                  >
                    <Icon name={m.status === "sent" ? "check" : "clock"} size={11} />
                  </span>
                )}
                {mine && m.kind !== "text" && (
                  <span title={t.chat.queued} aria-label={t.chat.queued}>
                    <Icon name="clock" size={11} />
                  </span>
                )}
                {formatTime(m.timestamp, locale)}
              </div>
            </div>
          );
        })}
        <div ref={endRef} />
      </div>

      <div className="relative border-t border-line bg-surface p-3">
        {menuOpen && (
          <>
            <div className="fixed inset-0 z-10" onMouseDown={() => setMenuOpen(false)} />
            <div className="pop-in absolute bottom-full left-3 z-20 mb-2 w-52 overflow-hidden rounded-2xl bg-surface p-1.5 shadow-pop">
              <MenuItem icon="file" label={t.chat.pickFile} onClick={() => void pick(false)} />
              <MenuItem icon="folder" label={t.chat.pickFolder} onClick={() => void pick(true)} />
            </div>
          </>
        )}
        <div className="flex items-center gap-2">
          <button
            onClick={() => setMenuOpen((v) => !v)}
            title={t.chat.attach}
            aria-label={t.chat.attach}
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-muted transition hover:bg-subtle hover:text-ink"
          >
            <Icon name="clip" size={20} />
          </button>
          <input
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                e.preventDefault();
                submit();
              }
            }}
            placeholder={t.chat.placeholder}
            className="h-10 flex-1 rounded-full border border-line bg-bg px-4 text-sm placeholder:text-muted/70 focus:border-accent focus:outline-none"
          />
          <button
            onClick={submit}
            disabled={!text.trim()}
            title={t.chat.send}
            aria-label={t.chat.send}
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full bg-accent text-accent-fg transition hover:brightness-105 disabled:opacity-30"
          >
            <Icon name="send" size={18} />
          </button>
        </div>
      </div>

      {dragging && (
        <div className="pointer-events-none absolute inset-3 z-30 flex items-center justify-center rounded-3xl border-2 border-dashed border-accent bg-accent-soft/90">
          <div className="flex flex-col items-center gap-2 text-accent">
            <Icon name="clip" size={32} />
            <span className="text-sm font-bold">{t.chat.dropHint}</span>
          </div>
        </div>
      )}
    </section>
  );
}

function MenuItem({ icon, label, onClick }: { icon: "file" | "folder"; label: string; onClick: () => void }) {
  return (
    <button
      onClick={onClick}
      className="flex w-full items-center gap-3 rounded-xl px-3 py-2.5 text-sm font-medium transition hover:bg-subtle"
    >
      <Icon name={icon} size={18} className="text-muted" />
      {label}
    </button>
  );
}

function FileCard({
  t,
  card,
  mine,
  onDecision,
}: {
  t: Dict;
  card: FileCardData;
  mine: boolean;
  onDecision: (s: "accepted" | "rejected", destDir?: string) => Promise<string | null>;
}) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const accept = async () => {
    setError(null);
    let dest: string | null = await api.consumeE2eDialogPath().catch(() => null);
    if (!dest) {
      const picked = await open({ directory: true, multiple: false });
      if (typeof picked !== "string") return;
      dest = picked;
    }
    if (!(await api.hasSpace(dest, card.totalBytes))) {
      setError(t.chat.notEnoughSpace);
      return;
    }
    setBusy(true);
    const err = await onDecision("accepted", dest);
    setBusy(false);
    if (err) setError(err);
  };

  const reject = async () => {
    setBusy(true);
    const err = await onDecision("rejected");
    setBusy(false);
    if (err) setError(err);
  };

  const meta = card.isFolder
    ? `${t.chat.folder} · ${t.chat.fileCount(card.fileCount)} · ${formatBytes(card.totalBytes)}`
    : formatBytes(card.totalBytes);
  const pct = Math.min(100, Math.max(0, card.progress ?? 0));

  return (
    <div className="w-72 max-w-full space-y-3 rounded-2xl bg-surface p-4 shadow-card">
      {(card.dangerous || card.doubleExt) && !mine && (
        <div className="flex items-start gap-2 rounded-xl bg-danger-soft p-2.5 text-xs font-medium text-danger">
          <Icon name="alert" size={15} className="mt-px shrink-0" />
          {card.doubleExt ? t.chat.warnDoubleExt : t.chat.warnExecutable}
        </div>
      )}
      <div className="flex items-center gap-3">
        <div className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent">
          <Icon name={card.isFolder ? "folder" : "file"} size={22} />
        </div>
        <div className="min-w-0">
          <div className="truncate text-sm font-semibold">{card.name}</div>
          <div className="text-xs text-muted">{meta}</div>
        </div>
      </div>

      {card.status === "queued" && <p className="text-xs text-muted">{t.chat.fileQueued}</p>}
      {card.status === "offered" && <p className="text-xs text-muted">{t.chat.waitingApproval}</p>}
      {card.status === "pending" && !mine && (
        <div className="space-y-2">
          <div className="flex gap-2">
            <button
              disabled={busy}
              onClick={() => void accept()}
              className="flex-1 rounded-xl bg-accent py-2 text-xs font-bold text-accent-fg transition hover:brightness-105 disabled:opacity-40"
            >
              {t.chat.accept}
            </button>
            <button
              disabled={busy}
              onClick={() => void reject()}
              className="flex-1 rounded-xl bg-subtle py-2 text-xs font-semibold transition hover:bg-line/70 disabled:opacity-40"
            >
              {t.chat.reject}
            </button>
          </div>
          {error && <p className="text-xs text-danger">{error}</p>}
        </div>
      )}
      {card.status === "transferring" && (
        <div className="space-y-1.5">
          <div className="flex justify-between text-xs text-muted">
            <span>{t.chat.transferring}</span>
            <span className="font-mono">{pct}%</span>
          </div>
          <div className="h-2 w-full overflow-hidden rounded-full bg-subtle">
            <div className="h-full rounded-full bg-accent transition-all" style={{ width: `${pct}%` }} />
          </div>
        </div>
      )}
      {card.status === "completed" && (
        <p className="flex items-center gap-1.5 text-xs font-semibold text-success">
          <Icon name="check" size={14} />
          {t.chat.completed}
        </p>
      )}
      {card.status === "rejected" && <p className="text-xs font-semibold text-muted">{t.chat.rejected}</p>}
      {card.status === "failed" && (
        <p className="text-xs font-semibold text-danger">{card.error || t.chat.failed}</p>
      )}
    </div>
  );
}
