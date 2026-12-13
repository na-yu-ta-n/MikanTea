import { useEffect, useRef, useState } from "react";
import { extractInviteFromPng } from "../utils/businessCard";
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
  onDownloadCard,
  onClose,
}: {
  t: Dict;
  profile: Profile;
  selfPk: string;
  onSave: (p: Profile) => Promise<void>;
  onDownloadCard?: () => void;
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
        {onDownloadCard && (
          <Button variant="secondary" block onClick={onDownloadCard}>
            🪪 PNG
          </Button>
        )}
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
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  const loadCard = async (file: File | undefined) => {
    if (!file) return;
    setError(null);
    const extracted = await extractInviteFromPng(file);
    if (!extracted) {
      setError(t.add.invalidCode);
      return;
    }
    setCode(extracted);
  };

  const paste = async () => {
    try {
      setCode((await navigator.clipboard.readText()).trim());
      setError(null);
    } catch {
      /* clipboard access denied: the user can still paste with Ctrl+V */
    }
  };

  const submit = async () => {
    setBusy(true);
    setError(await onAdd(code));
    setBusy(false);
  };

  return (
    <Modal title={t.add.title} onClose={onClose}>
      <div className="space-y-4">
        <p className="text-sm text-muted">{t.add.body}</p>
        <textarea
          className={`${inputClass} resize-none font-mono text-xs`}
          rows={4}
          value={code}
          onChange={(e) => {
            setCode(e.target.value);
            setError(null);
          }}
          placeholder={t.add.placeholder}
          spellCheck={false}
          autoFocus
        />
        {error && <p className="rounded-xl bg-danger-soft p-3 text-xs text-danger">{error}</p>}
        <div className="flex flex-wrap gap-2">
          <Button variant="secondary" onClick={() => void paste()}>
            {t.add.paste}
          </Button>
          <input
            ref={fileRef}
            type="file"
            accept="image/png"
            className="hidden"
            onChange={(e) => {
              void loadCard(e.target.files?.[0]);
              e.target.value = "";
            }}
          />
          <Button variant="secondary" onClick={() => fileRef.current?.click()}>
            🪪 PNG
          </Button>
          <Button variant="primary" className="flex-1" disabled={!code.trim() || busy} onClick={() => void submit()}>
            {t.add.submit}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
