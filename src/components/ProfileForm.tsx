import { useRef, useState } from "react";
import { fileToAvatarDataUrl } from "../image";
import type { Dict } from "../i18n";
import type { Profile } from "../types";
import { Avatar, Button, Field, Icon, inputClass } from "./ui";

/** Photo + name + status + bio. Shared by first-run setup and the profile dialog. */
export function ProfileForm({
  t,
  value,
  onChange,
  seed,
}: {
  t: Dict;
  value: Profile;
  onChange: (p: Profile) => void;
  seed: string;
}) {
  const fileRef = useRef<HTMLInputElement>(null);
  const [photoError, setPhotoError] = useState(false);

  const onPickPhoto = async (file: File | undefined) => {
    if (!file) return;
    try {
      const url = await fileToAvatarDataUrl(file);
      setPhotoError(false);
      onChange({ ...value, avatarDataUrl: url });
    } catch {
      setPhotoError(true);
    }
  };

  return (
    <div className="space-y-5">
      <div className="flex items-center gap-4">
        <button
          type="button"
          onClick={() => fileRef.current?.click()}
          className="group relative rounded-full"
          aria-label={value.avatarDataUrl ? t.profile.photoChange : t.profile.photoAdd}
        >
          <Avatar src={value.avatarDataUrl} name={value.displayName} seed={seed} size={88} />
          <span className="absolute inset-0 flex items-center justify-center rounded-full bg-black/35 text-white opacity-0 transition group-hover:opacity-100 group-focus-visible:opacity-100">
            <Icon name="camera" size={24} />
          </span>
        </button>
        <div className="flex flex-col items-start gap-1.5">
          <Button variant="secondary" className="!py-2" onClick={() => fileRef.current?.click()}>
            <Icon name="camera" size={16} />
            {value.avatarDataUrl ? t.profile.photoChange : t.profile.photoAdd}
          </Button>
          {value.avatarDataUrl && (
            <Button
              variant="ghost"
              className="!py-1.5 !px-2 text-xs"
              onClick={() => onChange({ ...value, avatarDataUrl: null })}
            >
              {t.profile.photoRemove}
            </Button>
          )}
        </div>
        <input
          ref={fileRef}
          type="file"
          accept="image/*"
          className="hidden"
          onChange={(e) => {
            void onPickPhoto(e.target.files?.[0]);
            e.target.value = "";
          }}
        />
      </div>
      {photoError && <p className="text-xs text-danger">{t.profile.photoError}</p>}

      <Field label={t.profile.name} hint={t.profile.nameHint}>
        <input
          className={inputClass}
          value={value.displayName}
          maxLength={40}
          placeholder={t.profile.namePlaceholder}
          onChange={(e) => onChange({ ...value, displayName: e.target.value })}
          autoFocus
        />
      </Field>
      <Field label={t.profile.status}>
        <input
          className={inputClass}
          value={value.statusText}
          maxLength={80}
          placeholder={t.profile.statusPlaceholder}
          onChange={(e) => onChange({ ...value, statusText: e.target.value })}
        />
      </Field>
      <Field label={t.profile.bio}>
        <textarea
          className={`${inputClass} resize-none`}
          rows={3}
          maxLength={300}
          value={value.bio}
          placeholder={t.profile.bioPlaceholder}
          onChange={(e) => onChange({ ...value, bio: e.target.value })}
        />
      </Field>
    </div>
  );
}

/** Small card showing how a profile looks in a friend's list. */
export function ProfilePreview({ t, profile, seed }: { t: Dict; profile: Profile; seed: string }) {
  return (
    <div>
      <div className="mb-1.5 text-xs font-semibold text-muted">{t.profile.preview}</div>
      <div className="flex items-center gap-3 rounded-2xl bg-subtle p-3">
        <Avatar src={profile.avatarDataUrl} name={profile.displayName} seed={seed} size={44} />
        <div className="min-w-0">
          <div className="truncate text-sm font-semibold">
            {profile.displayName.trim() || t.profile.namePlaceholder}
          </div>
          <div className="truncate text-xs text-muted">{profile.statusText || "\u00A0"}</div>
        </div>
      </div>
    </div>
  );
}
