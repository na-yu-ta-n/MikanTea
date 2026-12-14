import { getCurrentWebview } from "@tauri-apps/api/webview";
import { useEffect, useRef, useState } from "react";
import { extractInviteFromPng, generateProfileCardPng } from "../utils/profileCard";
import { api } from "../api";
import type { Dict } from "../i18n";
import { Contact, Profile, contactName } from "../types";
import { ProfileForm, ProfilePreview } from "./ProfileForm";
import { Avatar, Button, Field, Icon, Modal, inputClass } from "./ui";

/* ───────────── My profile ───────────── */

export function ProfileDialog({
  t,
  profile,
  selfPk,
  onSave,
  onClose,
}: {
  t: Dict;
  profile: Profile;
  selfPk: string;
  onSave: (p: Profile) => Promise<void>;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState<Profile>(profile);
  const [busy, setBusy] = useState(false);
  const ready = draft.displayName.trim().length > 0;

  return (
    <Modal title={t.profile.editTitle} onClose={onClose}>
      <div className="space-y-5">
        <ProfileForm t={t} value={draft} onChange={setDraft} seed={selfPk} />
        <ProfilePreview t={t} profile={draft} seed={selfPk} />
        <Button
          variant="primary"
          block
          disabled={!ready || busy}
          onClick={async () => {
            setBusy(true);
            await onSave({ ...draft, displayName: draft.displayName.trim() });
            setBusy(false);
          }}
        >
          {t.common.save}
        </Button>
      </div>
    </Modal>
  );
}

/* ───────────── A friend's profile ───────────── */

export function PeerDialog({
  t,
  contact,
  selfPk,
  onSaveNickname,
  onClearHistory,
  onRemove,
  onClose,
}: {
  t: Dict;
  contact: Contact;
  selfPk: string;
  onSaveNickname: (nickname: string | null) => Promise<void>;
  onClearHistory: () => Promise<void>;
  onRemove: () => Promise<void>;
  onClose: () => void;
}) {
  const [nickname, setNickname] = useState(contact.nickname ?? "");
  const [emojis, setEmojis] = useState<string[]>([]);
  const [confirmRemove, setConfirmRemove] = useState(false);

  useEffect(() => {
    let alive = true;
    api
      .safetyEmojis(selfPk, contact.publicKeyHex)
      .then((e) => alive && setEmojis(e))
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [selfPk, contact.publicKeyHex]);

  const changed = nickname.trim() !== (contact.nickname ?? "");

  return (
    <Modal title={contactName(contact)} onClose={onClose}>
      <div className="space-y-6">
        <div className="flex flex-col items-center gap-2 text-center">
          <Avatar src={contact.avatarDataUrl} name={contactName(contact)} seed={contact.publicKeyHex} size={88} />
          <div className="text-lg font-bold">{contactName(contact)}</div>
          {contact.nickname && (
            <div className="text-xs text-muted">
              {t.peer.theirName}: {contact.displayName}
            </div>
          )}
          {contact.statusText && <div className="text-sm text-muted">{contact.statusText}</div>}
        </div>

        <div className="selectable rounded-2xl bg-subtle p-4 text-sm leading-relaxed">
          {contact.bio || <span className="text-muted">{t.peer.noBio}</span>}
        </div>

        <Field label={t.peer.nickname} hint={t.peer.nicknameHint}>
          <div className="flex gap-2">
            <input
              className={inputClass}
              value={nickname}
              maxLength={40}
              placeholder={contact.displayName}
              onChange={(e) => setNickname(e.target.value)}
            />
            <Button
              variant="secondary"
              disabled={!changed}
              onClick={() => void onSaveNickname(nickname.trim() || null)}
            >
              {t.common.save}
            </Button>
          </div>
        </Field>

        <div className="space-y-2 rounded-2xl border border-line p-4">
          <div className="flex items-center gap-2 text-sm font-bold">
            <Icon name="lock" size={16} className="text-success" />
            {t.peer.verifyTitle}
          </div>
          <div className="text-center text-3xl tracking-[0.3em]" aria-label="verification emojis">
            {emojis.join(" ") || "…"}
          </div>
          <p className="text-xs leading-relaxed text-muted">{t.peer.verifyBody}</p>
        </div>

        <div className="space-y-2">
          <Button variant="secondary" block onClick={() => void onClearHistory()}>
            <Icon name="trash" size={16} />
            {t.peer.clearHistory}
          </Button>
          <p className="text-center text-xs text-muted">{t.peer.clearHint}</p>

          {!confirmRemove ? (
            <Button variant="danger" block onClick={() => setConfirmRemove(true)}>
              {t.peer.removeFriend}
            </Button>
          ) : (
            <div className="space-y-2 rounded-2xl bg-danger-soft p-3">
              <p className="text-xs text-danger">{t.peer.removeConfirm}</p>
              <div className="flex gap-2">
                <Button variant="ghost" className="flex-1" onClick={() => setConfirmRemove(false)}>
                  {t.common.cancel}
                </Button>
                <Button variant="danger" className="flex-1 !bg-danger !text-white" onClick={() => void onRemove()}>
                  {t.common.delete}
                </Button>
              </div>
            </div>
          )}
        </div>
      </div>
    </Modal>
  );
}

/* ───────────── Add a friend ───────────── */

export function AddFriendDialog({
  t,
  onAdd,
  onClose,
}: {
  t: Dict;
  /** Resolves to an error message, or null on success. */
  onAdd: (code: string) => Promise<string | null>;
  onClose: () => void;
}) {
  const [code, setCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [card, setCard] = useState<{ url: string; code: string } | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  useEffect(() => () => { if (card) URL.revokeObjectURL(card.url); }, [card]);

  useEffect(() => {
    const unlistenPromise = getCurrentWebview().onDragDropEvent(async (e) => {
      if (e.payload.type === "enter" || e.payload.type === "over") {
        setDragging(true);
      } else if (e.payload.type === "leave") {
        setDragging(false);
      } else if (e.payload.type === "drop") {
        setDragging(false);
        const path = e.payload.paths?.[0];
        if (!path) return;
        try {
          const bytes = await api.readCardFileBytes(path);
          const blob = new Blob([new Uint8Array(bytes)], { type: "image/png" });
          const extracted = await extractInviteFromPng(blob).catch(() => null);
          if (!extracted) {
            setError(t.add.imageInvalid);
            return;
          }
          setError(null);
          setCode("");
          setCard({ url: URL.createObjectURL(blob), code: extracted });
          setNote(t.add.imageLoaded);
        } catch {
          setError(t.add.imageInvalid);
        }
      }
    });
    return () => {
      void unlistenPromise.then((u) => u());
    };
  }, [t]);

  const loadCard = async (file: File | undefined) => {
    if (!file) return;
    setError(null);
    setNote(null);
    const extracted = await extractInviteFromPng(file).catch(() => null);
    if (!extracted) {
      setError(t.add.imageInvalid);
      return;
    }
    // Show the card itself, not the raw code string: registration below uses the image.
    setCode("");
    setCard({ url: URL.createObjectURL(file), code: extracted });
    setNote(t.add.imageLoaded);
  };

  const paste = async () => {
    try {
      setCode((await navigator.clipboard.readText()).trim());
      setCard(null);
      setError(null);
      setNote(null);
    } catch {
      /* clipboard access denied: the user can still paste with Ctrl+V */
    }
  };

  const submit = async () => {
    setBusy(true);
    setError(await onAdd(card ? card.code : code));
    setBusy(false);
  };

  return (
    <Modal title={t.add.title} onClose={onClose}>
      <div
        className={`space-y-4 rounded-2xl ${dragging ? "ring-2 ring-accent ring-offset-4 ring-offset-surface" : ""}`}
        onDragOver={(e) => {
          e.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(e) => {
          e.preventDefault();
          setDragging(false);
          void loadCard(e.dataTransfer.files?.[0]);
        }}
      >
        <p className="text-sm text-muted">{t.add.body}</p>
        {card ? (
          <div className="space-y-2">
            <img
              src={card.url}
              alt={t.add.loadedCardAlt}
              draggable={false}
              className="w-full rounded-2xl border border-line shadow-card"
            />
            <Button variant="ghost" block onClick={() => { setCard(null); setNote(null); }}>
              {t.add.clearCard}
            </Button>
          </div>
        ) : (
          <textarea
            className={`${inputClass} resize-none font-mono text-xs`}
            rows={4}
            value={code}
            onChange={(e) => {
              setCode(e.target.value);
              setError(null);
              setNote(null);
            }}
            placeholder={t.add.placeholder}
            spellCheck={false}
            autoFocus
          />
        )}
        {error && <p className="rounded-xl bg-danger-soft p-3 text-xs text-danger">{error}</p>}
        {note && !error && <p className="rounded-xl bg-accent-soft p-3 text-xs text-accent">{note}</p>}
        <input
          ref={fileRef}
          type="file"
          accept="image/*"
          className="hidden"
          onChange={(e) => {
            void loadCard(e.target.files?.[0]);
            e.target.value = "";
          }}
        />
        <div className="grid grid-cols-2 gap-2">
          <Button variant="secondary" onClick={() => void paste()}>
            <Icon name="copy" size={16} />
            {t.add.paste}
          </Button>
          <Button variant="secondary" onClick={() => fileRef.current?.click()}>
            <Icon name="file" size={16} />
            {t.add.loadImage}
          </Button>
        </div>
        <p className="text-center text-xs text-muted">{t.add.dropHint}</p>
        <Button variant="primary" block disabled={!(card || code.trim()) || busy} onClick={() => void submit()}>
          {t.add.submit}
        </Button>
      </div>
    </Modal>
  );
}

/* ─────────── Share my profile ─────────── */

export function ShareProfileDialog({
  t,
  profile,
  selfPk,
  onToast,
  onClose,
}: {
  t: Dict;
  profile: Profile;
  selfPk: string;
  onToast: (msg: string) => void;
  onClose: () => void;
}) {
  const [code, setCode] = useState<string | null>(null);
  const [card, setCard] = useState<{ blob: Blob; url: string } | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    let url: string | null = null;
    (async () => {
      try {
        const c = await api.createInvite(profile, false);
        const compact = await api.createInvite(profile, true);
        const blob = await generateProfileCardPng(
          profile,
          selfPk,
          c,
          {
            label: t.share.cardLabel,
            footer: t.share.cardFooter,
          },
          compact
        );
        if (cancelled) return;
        url = URL.createObjectURL(blob);
        setCode(c);
        setCard({ blob, url });
      } catch {
        if (!cancelled) setFailed(true);
      }
    })();
    return () => {
      cancelled = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [profile, selfPk, t]);

  const copyCode = async () => {
    if (!code) return;
    try {
      await navigator.clipboard.writeText(code);
      onToast(t.share.codeCopied);
    } catch {
      onToast(t.common.genericError);
    }
  };

  const saveCard = () => {
    if (!card) return;
    const file = `MikanTea-${(profile.displayName.trim() || "profile").replace(/[\\/:*?"<>|\s]+/g, "_")}.png`;
    const a = document.createElement("a");
    a.href = card.url;
    a.download = file;
    a.click();
    onToast(t.share.cardSaved(file));
  };

  const copyCard = async () => {
    if (!card) return;
    try {
      await navigator.clipboard.write([new ClipboardItem({ "image/png": card.blob })]);
      onToast(t.share.cardCopied);
    } catch {
      onToast(t.share.cardCopyUnsupported);
    }
  };

  return (
    <Modal title={t.share.title} onClose={onClose} width="max-w-xl">
      <div className="space-y-5">
        <p className="text-sm text-muted">{t.share.body}</p>

        <section className="space-y-2">
          <div className="text-sm font-semibold">1. {t.share.codeTitle}</div>
          <p className="text-xs text-muted">{t.share.codeBody}</p>
          <Button variant="secondary" block disabled={!code} onClick={() => void copyCode()}>
            <Icon name="copy" size={16} />
            {code ? t.share.copyCode : t.share.preparing}
          </Button>
        </section>

        <section className="space-y-2 border-t border-line pt-4">
          <div className="text-sm font-semibold">2. {t.share.cardTitle}</div>
          <p className="text-xs text-muted">{t.share.cardBody}</p>
          {card ? (
            <img
              src={card.url}
              alt={t.share.cardLabel}
              draggable={false}
              className="w-full rounded-2xl border border-line shadow-card"
            />
          ) : (
            <div className="flex aspect-[1200/630] w-full items-center justify-center rounded-2xl bg-subtle text-xs text-muted">
              {failed ? t.common.genericError : t.share.preparing}
            </div>
          )}
          <div className="grid grid-cols-2 gap-2">
            <Button variant="primary" disabled={!card} onClick={saveCard}>
              <Icon name="download" size={16} />
              {t.share.saveCard}
            </Button>
            <Button variant="secondary" disabled={!card} onClick={() => void copyCard()}>
              <Icon name="copy" size={16} />
              {t.share.copyCard}
            </Button>
          </div>
        </section>
      </div>
    </Modal>
  );
}
