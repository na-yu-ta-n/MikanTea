import { useState } from "react";
import { Dict } from "../i18n";
import { formatTime } from "../format";
import { ChatRecord, Contact, Profile, contactName } from "../types";
import { Avatar, Icon, IconButton } from "./ui";

interface Props {
  t: Dict;
  locale: string;
  selfPk: string;
  profile: Profile;
  contacts: Contact[];
  onlinePeers: Set<string>;
  history: Record<string, ChatRecord[]>;
  activePk: string | null;
  onSelect: (pk: string) => void;
  onAdd: () => void;
  onShare: () => void;
  onEditProfile: () => void;
  onUpdateStatus: (statusText: string) => Promise<void>;
  onSettings: () => void;
}

function preview(t: Dict, last: ChatRecord | undefined): string {
  if (!last) return t.sidebar.noMessages;
  if (last.kind === "file") {
    try {
      return `${t.sidebar.filePrefix}: ${(JSON.parse(last.body) as { name: string }).name}`;
    } catch {
      return t.sidebar.filePrefix;
    }
  }
  return last.body;
}

export default function Sidebar({
  t,
  locale,
  selfPk,
  profile,
  contacts,
  onlinePeers,
  history,
  activePk,
  onSelect,
  onAdd,
  onShare,
  onEditProfile,
  onUpdateStatus,
  onSettings,
}: Props) {
  const [editingStatus, setEditingStatus] = useState(false);
  const [statusDraft, setStatusDraft] = useState(profile.statusText);

  const commitStatus = async () => {
    setEditingStatus(false);
    const trimmed = statusDraft.trim();
    if (trimmed !== profile.statusText) {
      await onUpdateStatus(trimmed);
    }
  };
  return (
    <aside className="flex w-80 shrink-0 flex-col border-r border-line bg-surface">
      <div className="flex items-center justify-between px-5 pt-5 pb-2">
        <h1 className="text-lg font-bold tracking-tight">{t.sidebar.title}</h1>
        <div className="flex items-center gap-0.5">
          <IconButton icon="share" label={t.sidebar.shareProfile} onClick={onShare} />
          <IconButton icon="userPlus" label={t.sidebar.addFriend} onClick={onAdd} />
        </div>
      </div>

      <nav className="flex-1 space-y-0.5 overflow-y-auto px-2.5 py-2" aria-label={t.sidebar.title}>
        {contacts.length === 0 ? (
          <div className="mx-2 mt-6 rounded-2xl border border-dashed border-line p-6 text-center">
            <div className="mx-auto mb-3 flex h-11 w-11 items-center justify-center rounded-full bg-accent-soft text-accent">
              <Icon name="userPlus" size={22} />
            </div>
            <div className="text-sm font-semibold">{t.sidebar.emptyTitle}</div>
            <div className="mt-1 text-xs text-muted">{t.sidebar.emptyHint}</div>
          </div>
        ) : (
          contacts.map((c) => {
            const msgs = history[c.publicKeyHex] ?? [];
            const last = msgs[msgs.length - 1];
            const active = c.publicKeyHex === activePk;
            const online = onlinePeers.has(c.publicKeyHex);
            return (
              <button
                key={c.publicKeyHex}
                onClick={() => onSelect(c.publicKeyHex)}
                aria-current={active}
                className={`flex w-full items-center gap-3 rounded-2xl px-3 py-2.5 text-left transition ${
                  active ? "bg-accent-soft" : "hover:bg-subtle"
                }`}
              >
                <div className="relative shrink-0">
                  <Avatar src={c.avatarDataUrl} name={contactName(c)} seed={c.publicKeyHex} size={46} />
                  {online && (
                    <span
                      className="absolute bottom-0 right-0 h-3 w-3 rounded-full border-2 border-surface bg-success"
                      title={t.chat.online}
                    />
                  )}
                </div>
                <div className="min-w-0 flex-1">
                  <div className="flex items-baseline justify-between gap-2">
                    <span className="truncate text-sm font-semibold">{contactName(c)}</span>
                    {last && (
                      <span className="shrink-0 text-[11px] text-muted">
                        {formatTime(last.timestamp, locale)}
                      </span>
                    )}
                  </div>
                  <div className="truncate text-xs text-muted">{preview(t, last)}</div>
                </div>
              </button>
            );
          })
        )}
      </nav>

      <div className="flex items-center gap-1 border-t border-line p-2.5">
        <div className="flex min-w-0 flex-1 items-center gap-3 rounded-2xl px-2.5 py-2">
          <button
            type="button"
            onClick={onEditProfile}
            title={t.sidebar.editProfile}
            className="shrink-0 rounded-full transition hover:opacity-80"
          >
            <Avatar src={profile.avatarDataUrl} name={profile.displayName} seed={selfPk} size={38} />
          </button>
          <div className="min-w-0 flex-1">
            <button
              type="button"
              onClick={onEditProfile}
              title={t.sidebar.editProfile}
              className="block w-full truncate text-left text-sm font-semibold hover:underline"
            >
              {profile.displayName}
            </button>
            {editingStatus ? (
              <input
                className="mt-0.5 w-full rounded-md border border-line bg-bg px-1.5 py-0.5 text-xs outline-none focus:border-accent"
                value={statusDraft}
                maxLength={80}
                placeholder={t.profile.statusPlaceholder}
                autoFocus
                onChange={(e) => setStatusDraft(e.target.value)}
                onBlur={() => void commitStatus()}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void commitStatus();
                  else if (e.key === "Escape") {
                    setStatusDraft(profile.statusText);
                    setEditingStatus(false);
                  }
                }}
              />
            ) : (
              <button
                type="button"
                onClick={() => {
                  setStatusDraft(profile.statusText);
                  setEditingStatus(true);
                }}
                title={t.profile.status}
                className="block w-full truncate text-left text-xs text-muted hover:text-ink"
              >
                {profile.statusText || t.profile.statusPlaceholder}
              </button>
            )}
          </div>
        </div>
        <IconButton icon="sliders" label={t.sidebar.settings} onClick={onSettings} />
      </div>
    </aside>
  );
}
