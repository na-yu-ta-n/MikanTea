import { ReactNode, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errCode } from "../api";
import { Dict, Locale, MESSAGES, detectLocale } from "../i18n";
import type { Profile } from "../types";
import { ProfileForm, ProfilePreview } from "./ProfileForm";
import { Button, Field, Icon, Logo, Modal, inputClass } from "./ui";

type Step = "lang" | "welcome" | "consent" | "profile" | "recovery";

interface Props {
  locale: Locale | null;
  onLocale: (l: Locale) => void;
  /** Set when an identity already exists on this device but no profile was created yet. */
  existingPk: string | null;
  onComplete: (pk: string, profile: Profile) => Promise<void>;
}

function Shell({ children, wide = false }: { children: ReactNode; wide?: boolean }) {
  return (
    <div className="h-full overflow-y-auto">
      <div className="min-h-full flex items-center justify-center p-6">
        <div className={`pop-in w-full ${wide ? "max-w-lg" : "max-w-md"}`}>{children}</div>
      </div>
    </div>
  );
}

export default function Onboarding({ locale, onLocale, existingPk, onComplete }: Props) {
  const t: Dict = MESSAGES[locale ?? detectLocale()];

  const [step, setStep] = useState<Step>(existingPk ? "profile" : locale ? "welcome" : "lang");
  const [consentIdx, setConsentIdx] = useState(0);
  const [pk, setPk] = useState<string | null>(existingPk);
  const [mnemonic, setMnemonic] = useState<string | null>(null);
  const [profile, setProfile] = useState<Profile>({
    displayName: "",
    avatarDataUrl: null,
    statusText: "",
    bio: "",
  });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [showRestore, setShowRestore] = useState(false);

  const finish = async () => {
    if (!pk) return;
    setBusy(true);
    try {
      await onComplete(pk, { ...profile, displayName: profile.displayName.trim() });
    } finally {
      setMnemonic(null);
      setBusy(false);
    }
  };

  const finishConsent = async () => {
    setBusy(true);
    setError(null);
    try {
      const id = await api.generateIdentity();
      setPk(id.publicKeyHex);
      setMnemonic(id.mnemonic);
      setStep("profile");
    } catch {
      setError(t.consent.keychainError);
    } finally {
      setBusy(false);
    }
  };

  /* ── Language ── */
  if (step === "lang") {
    return (
      <Shell>
        <div className="space-y-8 text-center">
          <Logo size={88} className="mx-auto" />
          <div className="space-y-1">
            <h1 className="text-xl font-bold">{t.lang.title}</h1>
            <p className="text-sm text-muted">{t.lang.subtitle}</p>
          </div>
          <div className="grid grid-cols-2 gap-3">
            {(["ja", "en"] as Locale[]).map((l) => (
              <Button
                key={l}
                variant="secondary"
                className="!py-4 !text-base"
                onClick={() => {
                  onLocale(l);
                  setStep("welcome");
                }}
              >
                {l === "ja" ? "日本語" : "English"}
              </Button>
            ))}
          </div>
        </div>
      </Shell>
    );
  }

  /* ── Welcome ── */
  if (step === "welcome") {
    return (
      <Shell>
        <div className="space-y-8 text-center">
          <Logo size={96} className="mx-auto" />
          <div className="space-y-2">
            <h1 className="text-2xl font-bold tracking-tight">MikanTeaParty</h1>
            <p className="text-sm text-muted leading-relaxed">{t.welcome.tagline}</p>
          </div>
          <ul className="space-y-2.5 text-left">
            {t.welcome.points.map((p) => (
              <li key={p} className="flex items-start gap-3 rounded-2xl bg-surface p-3.5 shadow-card">
                <span className="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-accent-soft text-accent">
                  <Icon name="check" size={13} />
                </span>
                <span className="text-sm">{p}</span>
              </li>
            ))}
          </ul>
          <div className="space-y-2">
            <Button variant="primary" block className="!py-3.5" onClick={() => setStep("consent")}>
              {t.welcome.start}
            </Button>
            <Button variant="ghost" block onClick={() => setShowRestore(true)}>
              {t.welcome.restore}
            </Button>
          </div>
        </div>
        {showRestore && (
          <RestoreDialog
            t={t}
            onClose={() => setShowRestore(false)}
            onRestored={(restoredPk) => {
              setPk(restoredPk);
              setMnemonic(null);
              setShowRestore(false);
              setStep("profile");
            }}
          />
        )}
      </Shell>
    );
  }

  /* ── Consent (3 short cards) ── */
  if (step === "consent") {
    const current = t.consent.steps[consentIdx];
    const last = consentIdx === t.consent.steps.length - 1;
    return (
      <Shell wide>
        <div className="space-y-6 rounded-3xl bg-surface p-8 shadow-card">
          <div className="flex items-center justify-between">
            <span className="text-xs font-semibold text-muted">{t.consent.header}</span>
            <div className="flex gap-1.5" aria-label={`${consentIdx + 1} / 3`}>
              {t.consent.steps.map((_, i) => (
                <span
                  key={i}
                  className={`h-1.5 w-7 rounded-full transition ${i <= consentIdx ? "bg-accent" : "bg-line"}`}
                />
              ))}
            </div>
          </div>
          <h1 className="text-xl font-bold leading-snug">{current.title}</h1>
          <p className="text-sm leading-relaxed text-ink/80">{current.body}</p>
          {error && <p className="rounded-xl bg-danger-soft p-3 text-xs text-danger">{error}</p>}
          <div className="flex gap-2 pt-2">
            <Button
              variant="ghost"
              onClick={() => (consentIdx === 0 ? setStep("welcome") : setConsentIdx(consentIdx - 1))}
            >
              {t.common.back}
            </Button>
            <Button
              variant="primary"
              className="flex-1"
              disabled={busy}
              onClick={() => (last ? void finishConsent() : setConsentIdx(consentIdx + 1))}
            >
              {current.button}
            </Button>
          </div>
        </div>
      </Shell>
    );
  }

  /* ── Profile ── */
  if (step === "profile") {
    const ready = profile.displayName.trim().length > 0;
    return (
      <Shell wide>
        <div className="space-y-6 rounded-3xl bg-surface p-8 shadow-card">
          <div className="space-y-1">
            <h1 className="text-xl font-bold">{t.profile.setupTitle}</h1>
            <p className="text-sm text-muted">{t.profile.setupSubtitle}</p>
          </div>
          <ProfileForm t={t} value={profile} onChange={setProfile} seed={pk ?? "me"} />
          <ProfilePreview t={t} profile={profile} seed={pk ?? "me"} />
          <Button
            variant="primary"
            block
            className="!py-3.5"
            disabled={!ready || busy}
            onClick={() => (mnemonic ? setStep("recovery") : void finish())}
          >
            {mnemonic ? t.common.next : t.profile.start}
          </Button>
        </div>
      </Shell>
    );
  }

  /* ── Recovery phrase ── */
  const words = (mnemonic ?? "").split(" ");
  return (
    <Shell wide>
      <div className="space-y-5 rounded-3xl bg-surface p-8 shadow-card">
        <div className="space-y-1.5">
          <h1 className="text-xl font-bold leading-snug">{t.recovery.title}</h1>
          <p className="text-sm leading-relaxed text-muted">{t.recovery.body}</p>
        </div>
        <ol className="selectable grid grid-cols-3 gap-2">
          {words.map((w, i) => (
            <li key={i} className="flex items-baseline gap-2 rounded-xl bg-subtle px-3 py-2.5 text-sm">
              <span className="w-4 text-right text-[11px] text-muted">{i + 1}</span>
              <span className="font-semibold">{w}</span>
            </li>
          ))}
        </ol>
        <p className="flex items-start gap-2 rounded-xl bg-warn-soft p-3 text-xs text-warn">
          <Icon name="alert" size={16} className="mt-px shrink-0" />
          {t.recovery.warning}
        </p>
        <div className="space-y-1 pt-1">
          <Button variant="primary" block className="!py-3.5" disabled={busy} onClick={() => void finish()}>
            {t.recovery.confirm}
          </Button>
          <Button variant="ghost" block disabled={busy} onClick={() => void finish()}>
            {t.recovery.later}
          </Button>
        </div>
      </div>
    </Shell>
  );
}

/* ───────────── Restore an existing account ───────────── */

function RestoreDialog({
  t,
  onClose,
  onRestored,
}: {
  t: Dict;
  onClose: () => void;
  onRestored: (pk: string) => void;
}) {
  const [tab, setTab] = useState<"phrase" | "file">("phrase");
  const [phrase, setPhrase] = useState("");
  const [filePath, setFilePath] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const chooseFile = async () => {
    const picked = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "MikanTeaParty backup", extensions: ["mikanbackup", "json"] }],
    });
    if (typeof picked === "string") setFilePath(picked);
  };

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      const pk =
        tab === "phrase"
          ? await api.restoreIdentity(phrase)
          : await api.importBackup(filePath ?? "", password);
      onRestored(pk);
    } catch (e) {
      const code = errCode(e);
      setError(
        code === "invalid_phrase"
          ? t.restore.invalidPhrase
          : code === "wrong_password"
          ? t.restore.wrongPassword
          : code === "invalid_backup"
          ? t.restore.invalidBackup
          : t.common.genericError
      );
    } finally {
      setBusy(false);
    }
  };

  const canSubmit = tab === "phrase" ? phrase.trim().split(/\s+/).length >= 12 : !!filePath && !!password;

  return (
    <Modal title={t.restore.title} onClose={onClose}>
      <div className="space-y-4">
        <div className="grid grid-cols-2 gap-1 rounded-xl bg-subtle p-1">
          {(["phrase", "file"] as const).map((k) => (
            <button
              key={k}
              onClick={() => {
                setTab(k);
                setError(null);
              }}
              className={`rounded-lg px-2 py-2 text-xs font-semibold transition ${
                tab === k ? "bg-surface text-ink shadow-card" : "text-muted"
              }`}
            >
              {k === "phrase" ? t.restore.tabPhrase : t.restore.tabFile}
            </button>
          ))}
        </div>

        {tab === "phrase" ? (
          <textarea
            className={`${inputClass} resize-none`}
            rows={3}
            value={phrase}
            onChange={(e) => setPhrase(e.target.value)}
            placeholder={t.restore.phrasePlaceholder}
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
          />
        ) : (
          <div className="space-y-3">
            <div className="flex items-center gap-3">
              <Button variant="secondary" onClick={() => void chooseFile()}>
                <Icon name="file" size={16} />
                {t.restore.chooseFile}
              </Button>
              <span className="min-w-0 truncate text-xs text-muted">
                {filePath ? filePath.split(/[\\/]/).pop() : t.restore.noFile}
              </span>
            </div>
            <Field label={t.restore.password}>
              <input
                type="password"
                className={inputClass}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
            </Field>
          </div>
        )}

        {error && <p className="rounded-xl bg-danger-soft p-3 text-xs text-danger">{error}</p>}
        <Button variant="primary" block disabled={!canSubmit || busy} onClick={() => void submit()}>
          {t.restore.submit}
        </Button>
      </div>
    </Modal>
  );
}
