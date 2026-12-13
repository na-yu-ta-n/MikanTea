import type { Dict } from "../i18n";
import { Button, Icon, Logo } from "./ui";

/** Shown when no friend is selected. Explains the two steps needed to start chatting. */
export default function EmptyState({
  t,
  copying,
  onCopyInvite,
  onShareCard,
  onAddFriend,
}: {
  t: Dict;
  copying?: boolean;
  onCopyInvite: () => void;
  onShareCard: () => void;
  onAddFriend: () => void;
}) {
  const steps = [
    { n: 1, title: t.empty.step1Title, body: t.empty.step1Body },
    { n: 2, title: t.empty.step2Title, body: t.empty.step2Body },
  ];
  return (
    <div className="flex flex-1 items-center justify-center overflow-y-auto p-8">
      <div className="pop-in w-full max-w-md space-y-7 text-center">
        <Logo size={80} className="mx-auto" />
        <h2 className="text-xl font-bold">{t.empty.title}</h2>
        <ol className="space-y-3 text-left">
          {steps.map((s) => (
            <li key={s.n} className="flex gap-4 rounded-2xl bg-surface p-4 shadow-card">
              <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-accent-soft text-sm font-bold text-accent">
                {s.n}
              </span>
              <div>
                <div className="text-sm font-semibold">{s.title}</div>
                <div className="mt-0.5 text-xs leading-relaxed text-muted">{s.body}</div>
              </div>
            </li>
          ))}
        </ol>
        <div className="grid grid-cols-2 gap-3">
          <Button variant="secondary" disabled={copying} onClick={onCopyInvite}>
            <Icon name="copy" size={16} />
            {copying ? t.empty.copyingMine : t.empty.copyMine}
          </Button>
          <Button variant="secondary" onClick={onShareCard}>
            <Icon name="share" size={16} />
            {t.empty.shareCard}
          </Button>
        </div>
        <Button variant="primary" block onClick={onAddFriend}>
          <Icon name="userPlus" size={16} />
          {t.empty.addFriend}
        </Button>
      </div>
    </div>
  );
}
