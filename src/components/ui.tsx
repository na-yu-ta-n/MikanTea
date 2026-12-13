import { ReactNode, useEffect } from "react";
import logo from "../assets/app-icon.png";

/* ───────────── Icons (inline SVG, stroke-based) ───────────── */

const PATHS = {
  plus: "M12 5v14M5 12h14",
  userPlus:
    "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM19 8v6M22 11h-6",
  sliders: "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6",
  clip: "M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48",
  send: "M22 2L11 13M22 2l-7 20-4-9-9-4 20-7z",
  camera:
    "M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2zM12 17a4 4 0 1 0 0-8 4 4 0 0 0 0 8z",
  copy: "M9 9h11v11H9zM5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1",
  check: "M20 6L9 17l-5-5",
  x: "M18 6L6 18M6 6l12 12",
  folder: "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z",
  file: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6",
  lock: "M5 11h14v10H5zM8 11V7a4 4 0 0 1 8 0v4",
  trash: "M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6",
  alert:
    "M12 9v4M12 17h.01M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z",
  eye: "M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
  chevronLeft: "M15 18l-6-6 6-6",
  clock: "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM12 6v6l4 2",
  download: "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3",
  share: "M4 12v7a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-7M16 6l-4-4-4 4M12 2v13",
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 18, className = "" }: { name: IconName; size?: number; className?: string }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
    >
      <path d={PATHS[name]} />
    </svg>
  );
}

/* ───────────── Brand ───────────── */

export function Logo({ size = 64, className = "" }: { size?: number; className?: string }) {
  return (
    <img
      src={logo}
      width={size}
      height={size}
      alt="MikanTeaParty"
      draggable={false}
      className={`rounded-[22%] shadow-card ${className}`}
    />
  );
}

/* ───────────── Avatar ───────────── */

const TONES = [
  "bg-[#f4a259] text-white",
  "bg-[#5b8e7d] text-white",
  "bg-[#6c8ebf] text-white",
  "bg-[#b5838d] text-white",
  "bg-[#8e7dbe] text-white",
  "bg-[#d1745a] text-white",
];

function toneFor(seed: string): string {
  let h = 0;
  for (let i = 0; i < seed.length; i++) h = (h * 31 + seed.charCodeAt(i)) >>> 0;
  return TONES[h % TONES.length];
}

/** Photo if present, otherwise the first letter of the name on a stable color. */
export function Avatar({
  src,
  name,
  seed,
  size = 40,
}: {
  src?: string | null;
  name: string;
  seed?: string;
  size?: number;
}) {
  const style = { width: size, height: size, fontSize: size * 0.42 };
  if (src) {
    return (
      <img
        src={src}
        alt=""
        draggable={false}
        style={style}
        className="shrink-0 rounded-full object-cover bg-subtle"
      />
    );
  }
  const letter = Array.from(name.trim())[0]?.toUpperCase() ?? "?";
  return (
    <div
      style={style}
      className={`shrink-0 rounded-full flex items-center justify-center font-semibold ${toneFor(
        seed ?? name
      )}`}
      aria-hidden="true"
    >
      {letter}
    </div>
  );
}

/* ───────────── Buttons ───────────── */

type Variant = "primary" | "secondary" | "ghost" | "danger";

const VARIANTS: Record<Variant, string> = {
  primary: "bg-accent text-accent-fg hover:brightness-105 active:brightness-95 disabled:opacity-40",
  secondary: "bg-subtle text-ink hover:bg-line/70 disabled:opacity-50",
  ghost: "text-muted hover:bg-subtle hover:text-ink disabled:opacity-50",
  danger: "bg-danger-soft text-danger hover:brightness-95 disabled:opacity-50",
};

export function Button({
  variant = "secondary",
  block = false,
  className = "",
  ...rest
}: React.ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant; block?: boolean }) {
  return (
    <button
      {...rest}
      className={`inline-flex items-center justify-center gap-2 rounded-xl px-4 py-2.5 text-sm font-semibold transition ${
        VARIANTS[variant]
      } ${block ? "w-full" : ""} ${className}`}
    />
  );
}

export function IconButton({
  icon,
  label,
  onClick,
  className = "",
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  className?: string;
}) {
  return (
    <button
      onClick={onClick}
      title={label}
      aria-label={label}
      className={`w-9 h-9 rounded-full flex items-center justify-center text-muted hover:bg-subtle hover:text-ink transition ${className}`}
    >
      <Icon name={icon} />
    </button>
  );
}

/* ───────────── Form field ───────────── */

export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <label className="block space-y-1.5">
      <span className="text-xs font-semibold text-muted">{label}</span>
      {children}
      {hint && <span className="block text-xs text-muted">{hint}</span>}
    </label>
  );
}

export const inputClass =
  "w-full rounded-xl border border-line bg-surface px-3.5 py-2.5 text-sm text-ink placeholder:text-muted/70 focus:border-accent focus:outline-none transition";

/* ───────────── Modal ───────────── */

export function Modal({
  title,
  onClose,
  children,
  width = "max-w-md",
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  width?: string;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div
      className="fixed inset-0 z-40 flex items-center justify-center bg-black/40 p-4"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={title}
        className={`pop-in w-full ${width} max-h-[90vh] flex flex-col rounded-3xl bg-surface shadow-pop`}
      >
        <div className="flex items-center justify-between px-6 pt-5 pb-3">
          <h2 className="text-base font-bold">{title}</h2>
          <IconButton icon="x" label="close" onClick={onClose} />
        </div>
        <div className="px-6 pb-6 overflow-y-auto">{children}</div>
      </div>
    </div>
  );
}

export function Toast({ message }: { message: string | null }) {
  if (!message) return null;
  return (
    <div className="pointer-events-none fixed bottom-6 left-1/2 z-50 -translate-x-1/2">
      <div className="pop-in rounded-full bg-ink px-4 py-2 text-sm font-medium text-bg shadow-pop">
        {message}
      </div>
    </div>
  );
}
