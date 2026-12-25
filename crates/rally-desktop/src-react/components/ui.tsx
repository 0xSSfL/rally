/** Shared presentational primitives. All classes are static for a small CSS build. */
import type { ButtonHTMLAttributes, ReactNode, SelectHTMLAttributes, InputHTMLAttributes } from "react";

import { Icon, type IconName } from "./icons";

type ButtonVariant = "primary" | "secondary" | "ghost" | "outline";
type ButtonSize = "xs" | "sm" | "icon";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  children?: ReactNode;
}

const BUTTON_VARIANTS: Record<ButtonVariant, string> = {
  primary: "bg-accent text-onaccent hover:opacity-90",
  secondary: "bg-surface text-foreground border border-border hover:bg-canvas",
  ghost: "text-muted hover:bg-surface hover:text-foreground",
  outline: "border border-border text-foreground hover:bg-surface",
};

const BUTTON_SIZES: Record<ButtonSize, string> = {
  xs: "h-7 gap-1.5 px-2 text-sm",
  sm: "h-8 gap-2 px-3 text-sm",
  icon: "size-8 justify-center",
};

export function Button({
  variant = "secondary",
  size = "sm",
  className = "",
  children,
  ...rest
}: ButtonProps) {
  return (
    <button
      type="button"
      className={`inline-flex shrink-0 items-center rounded-lg font-medium outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:pointer-events-none disabled:opacity-50 ${BUTTON_VARIANTS[variant]} ${BUTTON_SIZES[size]} ${className}`}
      {...rest}
    >
      {children}
    </button>
  );
}

export function IconButton({
  icon,
  label,
  className = "",
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { icon: IconName; label: string }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={`inline-flex size-8 shrink-0 items-center justify-center rounded-lg text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50 ${className}`}
      {...rest}
    >
      <Icon name={icon} className="size-4" />
    </button>
  );
}

export function Kbd({ children }: { children: ReactNode }) {
  return (
    <kbd dir="ltr" className="bidi-isolate rounded border border-border bg-canvas px-1.5 py-0.5 font-mono text-3xs tabular-nums text-muted">
      {children}
    </kbd>
  );
}

export function Badge({
  children,
  tone = "default",
}: {
  children: ReactNode;
  tone?: "default" | "accent" | "muted";
}) {
  const tones = {
    default: "border-border bg-surface text-foreground",
    accent: "border-accent/40 bg-accent/10 text-accent",
    muted: "border-border bg-canvas text-muted",
  };
  return (
    <span
      className={`inline-flex items-center rounded-md border px-1.5 py-0.5 text-11 font-medium tabular-nums ${tones[tone]}`}
    >
      {children}
    </span>
  );
}

export function Card({
  title,
  description,
  actions,
  children,
  className = "",
}: {
  title?: string;
  description?: string;
  actions?: ReactNode;
  children?: ReactNode;
  className?: string;
}) {
  return (
    // Styling ported from the reference `SettingsGroup` (grouped variant):
    // xl radius, faint border and translucent surface, divided rows.
    // `rally-card` is the glass hook (index.css): its background scales
    // with --glass-opacity and blurs when glass is on.
    <section className={`rally-card overflow-hidden rounded-xl border border-border/60 bg-surface/40 shadow-sm ${className}`}>
      {(title ?? actions) && (
        <header className="flex items-center justify-between gap-3 border-b border-border/50 px-4 py-3">
          <div className="min-w-0">
            {title && <h2 className="text-sm font-medium text-foreground">{title}</h2>}
            {description && <p className="mt-0.5 text-sm text-muted">{description}</p>}
          </div>
          {actions && <div className="flex shrink-0 items-center gap-1">{actions}</div>}
        </header>
      )}
      {children && <div className="p-4">{children}</div>}
    </section>
  );
}

export function Row({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <div className="flex items-center justify-between gap-4 border-b border-border py-3 last:border-b-0">
      <div className="min-w-0">
        <p className="text-sm text-foreground">{label}</p>
        {hint && <p className="mt-0.5 text-sm text-muted">{hint}</p>}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}

export function Toggle({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (value: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      className={`relative h-5 w-9 shrink-0 rounded-full outline-none transition-colors before:absolute before:inset-x-0 before:-inset-y-0.5 before:content-[''] focus-visible:ring-2 focus-visible:ring-accent ${
        checked ? "bg-accent" : "bg-canvas border border-border"
      }`}
    >
      <span
        className={`absolute top-0.5 size-4 rounded-full bg-foreground transition-all ${
          checked ? "left-[18px] bg-onaccent" : "left-0.5 opacity-60"
        }`}
      />
    </button>
  );
}

export function TextInput(props: InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      {...props}
      className={`h-8 rounded-lg border border-border bg-canvas px-2.5 text-sm text-foreground outline-none placeholder:text-muted focus:border-accent focus-visible:ring-1 focus-visible:ring-accent ${props.className ?? ""}`}
    />
  );
}

export function Select(props: SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <select
      {...props}
      className={`h-8 rounded-lg border border-border bg-canvas px-2 text-sm text-foreground outline-none focus:border-accent focus-visible:ring-1 focus-visible:ring-accent ${props.className ?? ""}`}
    />
  );
}

export function Checkbox({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean;
  onChange: (value: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative grid size-4 shrink-0 place-items-center rounded border outline-none before:absolute before:-inset-1 before:content-[''] focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50 ${
        checked ? "border-accent bg-accent text-onaccent" : "border-border bg-canvas"
      }`}
    >
      {checked && <Icon name="check" className="size-3" strokeWidth={3} />}
    </button>
  );
}

export function EmptyState({
  icon,
  title,
  description,
  action,
}: {
  icon?: IconName;
  title: string;
  description?: string;
  action?: ReactNode;
}) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center px-6 py-16 text-center">
      {icon && (
        <div className="mb-4 grid size-10 place-items-center rounded-lg border border-border bg-surface text-muted">
          <Icon name={icon} className="size-5" />
        </div>
      )}
      <h2 className="text-sm font-medium text-foreground">{title}</h2>
      {description && <p className="mt-1 max-w-sm text-sm text-muted">{description}</p>}
      {action && <div className="mt-4">{action}</div>}
    </div>
  );
}

export function PageHeader({
  eyebrow,
  title,
  description,
  actions,
}: {
  eyebrow?: string;
  title: string;
  description?: string;
  actions?: ReactNode;
}) {
  return (
    <header className="flex shrink-0 items-start justify-between gap-4 border-b border-border px-6 py-4">
      <div className="min-w-0">
        {eyebrow && <p className="mb-1 text-11 font-medium uppercase tracking-wide text-muted">{eyebrow}</p>}
        <h1 className="text-lg font-semibold tracking-tight text-foreground">{title}</h1>
        {description && <p className="mt-1 text-sm text-muted">{description}</p>}
      </div>
      {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
    </header>
  );
}

export function Page({
  eyebrow,
  title,
  description,
  actions,
  children,
}: {
  eyebrow?: string;
  title: string;
  description?: string;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <main className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
      <PageHeader eyebrow={eyebrow} title={title} description={description} actions={actions} />
      <div className="min-h-0 flex-1 overflow-y-auto p-6">{children}</div>
    </main>
  );
}
