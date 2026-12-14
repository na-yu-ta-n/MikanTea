import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errCode } from "./api";
import ChatView from "./components/ChatView";
import { AddFriendDialog, PeerDialog, ProfileDialog, ShareProfileDialog } from "./components/Dialogs";
import EmptyState from "./components/EmptyState";
import Onboarding from "./components/Onboarding";
import SettingsDialog from "./components/SettingsDialog";
import Sidebar from "./components/Sidebar";
import { Button, Logo, Toast } from "./components/ui";
import { Locale, MESSAGES, detectLocale } from "./i18n";
import {
  Bootstrap,
  ChatRecord,
  Contact,
  FileCardData,
  Profile,
  contactName,
} from "./types";

type Phase = "loading" | "error" | "onboarding" | "ready";
type DialogKind = "profile" | "settings" | "add" | "peer" | "share" | null;

const asLocale = (v: string | null): Locale | null => (v === "ja" || v === "en" ? v : null);

const APP_VERSION = "1.0.10";

function isNewerVersion(latestTag: string, current: string): boolean {
  const parse = (v: string) =>
    v
      .replace(/^v/i, "")
      .split(".")
      .map((n) => parseInt(n, 10) || 0);
  const a = parse(latestTag);
  const b = parse(current);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const diff = (a[i] ?? 0) - (b[i] ?? 0);
    if (diff !== 0) return diff > 0;
  }
  return false;
}

export default function App() {
  const [phase, setPhase] = useState<Phase>("loading");
  const [locale, setLocaleState] = useState<Locale | null>(null);
  const [existingPk, setExistingPk] = useState<string | null>(null);

  const [selfPk, setSelfPk] = useState("");
  const [profile, setProfile] = useState<Profile | null>(null);
  const [contacts, setContacts] = useState<Contact[]>([]);
  const [history, setHistory] = useState<Record<string, ChatRecord[]>>({});
  const [activePk, setActivePk] = useState<string | null>(null);
  const [savedPort, setSavedPort] = useState<number | null>(null);
  const [savedForwardedPort, setSavedForwardedPort] = useState<number | null>(null);
  const [updateInfo, setUpdateInfo] = useState<{ version: string; url: string } | null>(null);
  const [activePort, setActivePort] = useState<number | null>(null);
  const [nostrRelays, setNostrRelays] = useState<string[]>([]);
  const [onlinePeers, setOnlinePeers] = useState<Set<string>>(new Set());
  const [peerDiag, setPeerDiag] = useState<Record<string, string>>({});
  const [copyingInvite, setCopyingInvite] = useState(false);

  const [dialog, setDialog] = useState<DialogKind>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<number | undefined>(undefined);

  const effectiveLocale: Locale = locale ?? detectLocale();
  const t = MESSAGES[effectiveLocale];

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 2200);
  }, []);

  /* ───────── Startup ───────── */

  /** (Re)start the P2P node. Falls back to an automatic port if the chosen one is unavailable. */
  const startNode = useCallback(
    async (pk: string, port: number | null, forwardedPort: number | null = null): Promise<string | null> => {
      try {
        setActivePort(await api.startNode(pk, port, forwardedPort));
        setOnlinePeers(new Set(await api.getOnlinePeers()));
        return null;
      } catch (e) {
        if (port !== null) {
          try {
            setActivePort(await api.startNode(pk, null, forwardedPort));
          } catch {
            /* node stays offline; chat history is still usable */
          }
        }
        return errCode(e);
      }
    },
    []
  );

  const enterReady = useCallback(
    async (b: Bootstrap, loc: Locale) => {
      if (!b.publicKeyHex || !b.profile) return;
      const histories = await Promise.all(
        b.contacts.map(async (c) => [c.publicKeyHex, await api.listMessages(c.publicKeyHex)] as const)
      );
      setLocaleState(loc);
      setSelfPk(b.publicKeyHex);
      setProfile(b.profile);
      setContacts(b.contacts);
      setHistory(Object.fromEntries(histories));
      setSavedPort(b.udpPort);
      setSavedForwardedPort(b.forwardedPort);
      setNostrRelays(b.nostrRelays ?? []);
      setPhase("ready");
      void startNode(b.publicKeyHex, b.udpPort, b.forwardedPort);
    },
    [startNode]
  );

  const boot = useCallback(async () => {
    setPhase("loading");
    try {
      const b = await api.bootstrap();
      const saved = asLocale(b.locale);
      if (b.publicKeyHex && b.profile) {
        await enterReady(b, saved ?? detectLocale());
      } else {
        // An existing identity without a profile continues at the profile step.
        setLocaleState(saved ?? (b.publicKeyHex ? detectLocale() : null));
        setExistingPk(b.publicKeyHex);
        setPhase("onboarding");
      }
    } catch (e) {
      // Never fall through to onboarding here: it would create a new identity
      // and could replace one we merely failed to read.
      console.error(e);
      setPhase("error");
    }
  }, [enterReady]);

  useEffect(() => {
    const onCtx = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA")) return;
      e.preventDefault();
    };
    window.addEventListener("contextmenu", onCtx);
    return () => window.removeEventListener("contextmenu", onCtx);
  }, []);

  useEffect(() => {
    void boot();
  }, [boot]);

  useEffect(() => {
    let cancelled = false;
    fetch("https://api.github.com/repos/na-yu-ta-n/MikanTea/releases/latest", {
      headers: { Accept: "application/vnd.github+json" },
    })
      .then((r) => (r.ok ? r.json() : null))
      .then((data: { tag_name?: string; html_url?: string } | null) => {
        if (cancelled || !data?.tag_name || !data?.html_url) return;
        if (isNewerVersion(data.tag_name, APP_VERSION)) {
          setUpdateInfo({ version: data.tag_name, url: data.html_url });
        }
      })
      .catch(() => {
        /* ignore offline / rate-limit errors */
      });
    return () => {
      cancelled = true;
    };
  }, []);

  /* ───────── Real-time P2P events ───────── */

  useEffect(() => {
    if (phase !== "ready") return;
    let alive = true;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      const u1 = await listen<{ pk: string; online: boolean }>("p2p://peer-status", (e) => {
        if (!alive) return;
        setOnlinePeers((prev) => {
          const next = new Set(prev);
          if (e.payload.online) next.add(e.payload.pk);
          else next.delete(e.payload.pk);
          return next;
        });
      });
      const uProfile = await listen<Contact>("p2p://peer-profile", (e) => {
        if (!alive) return;
        const updated = e.payload;
        setContacts((prev) => prev.map((c) => (c.publicKeyHex === updated.publicKeyHex ? updated : c)));
      });
      const u2 = await listen<ChatRecord>("p2p://chat", (e) => {
        if (!alive) return;
        const rec = e.payload;
        setHistory((h) => {
          const list = h[rec.peerPkHex] ?? [];
          if (list.some((m) => m.id === rec.id)) return h;
          return { ...h, [rec.peerPkHex]: [...list, rec] };
        });
      });
      const u3 = await listen<{ peerPkHex: string; id: string }>("p2p://message-ack", (e) => {
        if (!alive) return;
        const { peerPkHex, id } = e.payload;
        setHistory((h) => ({
          ...h,
          [peerPkHex]: (h[peerPkHex] ?? []).map((m) =>
            m.id === id ? { ...m, status: "sent" } : m
          ),
        }));
      });
      const u4 = await listen<{
        peerPkHex: string;
        transferId: string;
        messageId: string;
        progress: number;
      }>("p2p://transfer-progress", (e) => {
        if (!alive) return;
        const { peerPkHex, messageId, progress } = e.payload;
        setHistory((h) => ({
          ...h,
          [peerPkHex]: (h[peerPkHex] ?? []).map((m) => {
            if (m.id !== messageId || m.kind !== "file") return m;
            try {
              const card = JSON.parse(m.body) as FileCardData;
              return { ...m, body: JSON.stringify({ ...card, status: "transferring", progress }) };
            } catch {
              return m;
            }
          }),
        }));
      });
      const u5 = await listen<{
        peerPkHex: string;
        transferId: string;
        messageId: string;
        status: FileCardData["status"];
        progress: number;
        savedPath?: string | null;
        error?: string | null;
      }>("p2p://transfer-update", (e) => {
        if (!alive) return;
        const { peerPkHex, messageId, status, progress, savedPath, error } = e.payload;
        setHistory((h) => ({
          ...h,
          [peerPkHex]: (h[peerPkHex] ?? []).map((m) => {
            if (m.id !== messageId || m.kind !== "file") return m;
            try {
              const card = JSON.parse(m.body) as FileCardData;
              return {
                ...m,
                body: JSON.stringify({ ...card, status, progress, savedPath, error }),
              };
            } catch {
              return m;
            }
          }),
        }));
      });
      const u6 = await listen<{ pk: string; reason: string | null }>("p2p://peer-diag", (e) => {
        if (!alive) return;
        setPeerDiag((prev) => {
          const next = { ...prev };
          if (e.payload.reason) next[e.payload.pk] = e.payload.reason;
          else delete next[e.payload.pk];
          return next;
        });
      });
      if (alive) {
        unlisteners.push(u1, u2, u3, u4, u5, u6);
      } else {
        u1();
        u2();
        u3();
        u4();
        u5();
        u6();
      }
    };
    void setup();

    return () => {
      alive = false;
      unlisteners.forEach((fn) => fn());
    };
  }, [phase]);

  /* ───────── Settings ───────── */

  const changeLocale = (l: Locale) => {
    setLocaleState(l);
    void api.saveSetting("locale", l);
  };

  const applyPort = async (port: number | null): Promise<string | null> => {
    const err = await startNode(selfPk, port, savedForwardedPort);
    if (err) return err === "port_unavailable" ? t.settings.portUnavailable : t.common.genericError;
    await api.saveSetting("udp_port", String(port ?? 0));
    setSavedPort(port);
    return null;
  };

  const applyForwardedPort = async (port: number | null): Promise<string | null> => {
    const err = await startNode(selfPk, savedPort, port);
    if (err) return t.common.genericError;
    await api.saveSetting("forwarded_port", String(port ?? 0));
    setSavedForwardedPort(port);
    return null;
  };

  const saveRelays = async (next: string[]) => {
    const saved = await api.saveNostrRelays(next);
    setNostrRelays(saved);
  };

  /* ───────── Onboarding ───────── */

  const completeOnboarding = async (pk: string, p: Profile) => {
    const loc = locale ?? detectLocale();
    await api.saveSetting("locale", loc);
    await api.saveProfile(p);
    const b = await api.bootstrap();
    await enterReady({ ...b, publicKeyHex: pk, profile: p }, loc);
  };

  /* ───────── Contacts ───────── */

  const activeContact = contacts.find((c) => c.publicKeyHex === activePk) ?? null;

  const sortedContacts = useMemo(() => {
    const lastTs = (c: Contact) => {
      const h = history[c.publicKeyHex];
      return h && h.length ? h[h.length - 1].timestamp : c.addedAt * 1000;
    };
    return [...contacts].sort((a, b) => lastTs(b) - lastTs(a));
  }, [contacts, history]);

  const copyInvite = async () => {
    if (!profile || copyingInvite) return;
    setCopyingInvite(true);
    try {
      const code = await api.createInvite(profile);
      await navigator.clipboard.writeText(code);
      showToast(t.common.copied);
    } catch {
      showToast(t.common.genericError);
    } finally {
      setCopyingInvite(false);
    }
  };

  const addFriend = async (code: string): Promise<string | null> => {
    try {
      const c = await api.addContact(code.trim());
      setContacts((prev) => [c, ...prev.filter((x) => x.publicKeyHex !== c.publicKeyHex)]);
      setHistory((h) => (h[c.publicKeyHex] ? h : { ...h, [c.publicKeyHex]: [] }));
      setActivePk(c.publicKeyHex);
      setDialog(null);
      showToast(t.add.added(contactName(c)));
      return null;
    } catch (e) {
      const code = errCode(e);
      return code === "self_code"
        ? t.add.selfCode
        : code === "invalid_signature"
        ? t.add.invalidSignature
        : code === "invalid_code"
        ? t.add.invalidCode
        : t.common.genericError;
    }
  };

  const saveNickname = async (nickname: string | null) => {
    if (!activeContact) return;
    await api.setNickname(activeContact.publicKeyHex, nickname);
    setContacts((prev) =>
      prev.map((c) => (c.publicKeyHex === activeContact.publicKeyHex ? { ...c, nickname } : c))
    );
  };

  const removeFriend = async () => {
    if (!activeContact) return;
    const pk = activeContact.publicKeyHex;
    await api.deleteContact(pk);
    setContacts((prev) => prev.filter((c) => c.publicKeyHex !== pk));
    setHistory(({ [pk]: _gone, ...rest }) => rest);
    setActivePk(null);
    setDialog(null);
  };

  /* ───────── Messages ───────── */

  const appendRecord = async (rec: ChatRecord) => {
    await api.saveMessage(rec);
    setHistory((h) => ({ ...h, [rec.peerPkHex]: [...(h[rec.peerPkHex] ?? []), rec] }));
  };

  const clearHistory = async (pk: string) => {
    await api.clearMessages(pk);
    setHistory((h) => ({ ...h, [pk]: [] }));
    showToast(t.peer.historyCleared);
  };

  const sendText = (text: string) => {
    if (!activePk) return;
    if (text === "/clear") {
      void clearHistory(activePk);
      return;
    }
    void (async () => {
      try {
        const rec = await api.sendChatMessage(activePk, text);
        setHistory((h) => ({ ...h, [activePk]: [...(h[activePk] ?? []), rec] }));
      } catch {
        showToast(t.common.genericError);
      }
    })();
  };

  /** Phase 1 of the transfer protocol: only metadata is prepared & sent. Zero payload bytes sent. */
  const sendPaths = async (paths: string[]) => {
    if (!activePk) return;
    if (paths.length > 0) {
      try {
        const rec =
          paths.length > 1
            ? await api.sendFilesBundleOffer(activePk, paths)
            : await api.sendFileOffer(activePk, paths[0]);
        setHistory((h) => ({ ...h, [activePk]: [...(h[activePk] ?? []), rec] }));
      } catch {
        showToast(t.common.genericError);
      }
    }
  };

  const decideFile = async (
    msg: ChatRecord,
    status: "accepted" | "rejected",
    destDir?: string
  ): Promise<string | null> => {
    const card = JSON.parse(msg.body) as FileCardData;
    try {
      if (status === "accepted") {
        if (!destDir) return null;
        await api.acceptFileTransfer(card.transferId, destDir);
      } else {
        await api.rejectFileTransfer(card.transferId);
      }
      return null;
    } catch (e) {
      const code = errCode(e);
      if (code === "insufficient_space") return t.chat.notEnoughSpace;
      return t.common.genericError;
    }
  };

  /* ───────── Render ───────── */

  if (phase === "loading") {
    return (
      <div className="flex h-full items-center justify-center">
        <Logo size={72} className="animate-pulse" />
      </div>
    );
  }

  if (phase === "error") {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-4 p-8 text-center">
        <Logo size={64} />
        <p className="max-w-sm text-sm text-muted">{t.consent.keychainError}</p>
        <Button variant="primary" onClick={() => void boot()}>
          {t.common.retry}
        </Button>
      </div>
    );
  }

  if (phase === "onboarding") {
    return (
      <Onboarding
        locale={locale}
        onLocale={changeLocale}
        existingPk={existingPk}
        onComplete={completeOnboarding}
      />
    );
  }

  if (!profile) return null;

  return (
    <div className="flex h-full">
      <Sidebar
        t={t}
        locale={effectiveLocale}
        selfPk={selfPk}
        profile={profile}
        contacts={sortedContacts}
        onlinePeers={onlinePeers}
        history={history}
        activePk={activePk}
        onSelect={setActivePk}
        onAdd={() => setDialog("add")}
        onShare={() => setDialog("share")}
        onEditProfile={() => setDialog("profile")}
        onUpdateStatus={async (statusText) => {
          if (!profile) return;
          const next = { ...profile, statusText };
          await api.saveProfile(next);
          setProfile(next);
        }}
        onSettings={() => setDialog("settings")}
      />

      <main className="flex min-w-0 flex-1">
        {activeContact ? (
          <ChatView
            key={activeContact.publicKeyHex}
            t={t}
            locale={effectiveLocale}
            contact={activeContact}
            isOnline={onlinePeers.has(activeContact.publicKeyHex)}
            diagReason={peerDiag[activeContact.publicKeyHex] ?? null}
            messages={history[activeContact.publicKeyHex] ?? []}
            onSendText={sendText}
            onSendPaths={(p) => void sendPaths(p)}
            onFileDecision={(m, s, dest) => decideFile(m, s, dest)}
            onOpenProfile={() => setDialog("peer")}
          />
        ) : (
          <EmptyState
            t={t}
            copying={copyingInvite}
            onCopyInvite={() => void copyInvite()}
            onShareCard={() => setDialog("share")}
            onAddFriend={() => setDialog("add")}
          />
        )}
      </main>

      {dialog === "profile" && (
        <ProfileDialog
          t={t}
          profile={profile}
          selfPk={selfPk}
          onClose={() => setDialog(null)}
          onSave={async (p) => {
            await api.saveProfile(p);
            setProfile(p);
            setDialog(null);
          }}
        />
      )}
      {dialog === "add" && <AddFriendDialog t={t} onAdd={addFriend} onClose={() => setDialog(null)} />}
      {dialog === "share" && profile && (
        <ShareProfileDialog
          t={t}
          profile={profile}
          selfPk={selfPk}
          onToast={showToast}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "peer" && activeContact && (
        <PeerDialog
          t={t}
          contact={activeContact}
          selfPk={selfPk}
          onClose={() => setDialog(null)}
          onSaveNickname={saveNickname}
          onClearHistory={async () => {
            await clearHistory(activeContact.publicKeyHex);
            setDialog(null);
          }}
          onRemove={removeFriend}
        />
      )}
      {dialog === "settings" && (
        <SettingsDialog
          t={t}
          locale={effectiveLocale}
          onLocale={changeLocale}
          selfPk={selfPk}
          savedPort={savedPort}
          activePort={activePort}
          onApplyPort={applyPort}
          savedForwardedPort={savedForwardedPort}
          onApplyForwardedPort={applyForwardedPort}
          relays={nostrRelays}
          onSaveRelays={saveRelays}
          onToast={showToast}
          onClose={() => setDialog(null)}
        />
      )}

      <Toast message={toast} />
      {updateInfo && (
        <div className="fixed bottom-4 right-4 z-50 flex items-center gap-3 rounded-2xl border border-line bg-surface px-4 py-2.5 text-xs shadow-lg">
          <span>
            {effectiveLocale === "ja"
              ? `新しいバージョン (${updateInfo.version}) が公開されています`
              : `New version (${updateInfo.version}) is available`}
          </span>
          <a
            href={updateInfo.url}
            target="_blank"
            rel="noreferrer"
            className="font-semibold text-accent hover:underline"
          >
            {effectiveLocale === "ja" ? "ダウンロード" : "Download"}
          </a>
          <button
            onClick={() => setUpdateInfo(null)}
            aria-label="close"
            className="text-muted hover:text-ink"
          >
            ✕
          </button>
        </div>
      )}
    </div>
  );
}
