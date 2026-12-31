/** Shared presentational primitives. All classes are static for a small CSS build. */
import {
  Children,
  isValidElement,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type ChangeEvent,
  type KeyboardEvent,
  type ReactNode,
  type SelectHTMLAttributes,
  type InputHTMLAttributes,
} from "react";
import { createPortal } from "react-dom";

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

interface SelectOption {
  value: string;
  label: ReactNode;
  text: string;
  disabled: boolean;
  group?: string;
}

function optionText(node: ReactNode): string {
  if (node == null || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(optionText).join("");
  if (isValidElement<{ children?: ReactNode }>(node)) return optionText(node.props.children);
  return "";
}

function collectOptions(children: ReactNode, group?: string): SelectOption[] {
  const out: SelectOption[] = [];
  Children.forEach(children, (child) => {
    if (!isValidElement<{ value?: string | number; disabled?: boolean; label?: string; children?: ReactNode }>(child)) return;
    if (child.type === "optgroup") {
      out.push(...collectOptions(child.props.children, child.props.label));
    } else if (child.type === "option") {
      const text = optionText(child.props.children);
      out.push({
        value: String(child.props.value ?? text),
        label: child.props.children,
        text,
        disabled: !!child.props.disabled,
        group,
      });
    }
  });
  return out;
}

/**
 * Custom dropdown in Rally's own grammar. The native <select> rendered
 * with GTK chrome and a system menu that ignored the dark theme, radius
 * and type scale — the Settings dropdown ahmed rejected. Same props and
 * <option> children as the native element, so call sites are unchanged:
 * value/defaultValue, onChange (event.currentTarget.value), disabled,
 * aria-label, className (width utilities land on the wrapper).
 */
export function Select(props: SelectHTMLAttributes<HTMLSelectElement>) {
  const {
    children,
    className = "",
    value,
    defaultValue,
    onChange,
    disabled,
    id,
    name,
    "aria-label": ariaLabel,
    title,
    onBlur,
    onFocus,
    tabIndex,
    style,
    autoFocus,
  } = props;
  const options = useMemo(() => collectOptions(children), [children]);
  const [internal, setInternal] = useState(() => String(defaultValue ?? options[0]?.value ?? ""));
  const current = value !== undefined ? String(value) : internal;
  const selectedIndex = options.findIndex((option) => option.value === current);
  const selected = options[selectedIndex];
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(() => (selectedIndex >= 0 ? selectedIndex : options.findIndex((o) => !o.disabled)));
  const [menuPos, setMenuPos] = useState<{ left: number; top?: number; bottom?: number; width: number; maxHeight: number } | null>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const typeahead = useRef({ text: "", at: 0 });
  const listId = useId();

  useEffect(() => {
    if (!open) return;
    const onPointer = (event: PointerEvent) => {
      const t = event.target as Node;
      if (!wrapRef.current?.contains(t) && !listRef.current?.contains(t)) setOpen(false);
    };
    document.addEventListener("pointerdown", onPointer);
    return () => document.removeEventListener("pointerdown", onPointer);
  }, [open ]);

  useEffect(() => {
    if (open) {
      const list = listRef.current;
      const item = list?.querySelector<HTMLElement>(`[data-option-index="${active}"]`);
      if (list && item) {
        if (item.offsetTop < list.scrollTop) list.scrollTop = item.offsetTop;
        else if (item.offsetTop + item.offsetHeight > list.scrollTop + list.clientHeight)
          list.scrollTop = item.offsetTop + item.offsetHeight - list.clientHeight;
      }
    }
  }, [open, active]);

  const placeMenu = () => {
    const rect = buttonRef.current?.getBoundingClientRect();
    if (!rect) return;
    const width = Math.min(Math.max(rect.width, 180), 352, window.innerWidth - 16);
    const rtl = getComputedStyle(buttonRef.current!).direction === "rtl";
    const rawLeft = rtl ? rect.right - width : rect.left;
    const left = Math.max(8, Math.min(rawLeft, window.innerWidth - width - 8));
    const estHeight = Math.min(264, options.length * 36 + 16);
    const below = window.innerHeight - rect.bottom - 14;
    const above = rect.top - 14;
    const dropUp = below < estHeight && above > below;
    setMenuPos(
      dropUp
        ? { left, bottom: window.innerHeight - rect.top + 6, width, maxHeight: Math.max(80, Math.min(264, above)) }
        : { left, top: rect.bottom + 6, width, maxHeight: Math.max(80, Math.min(264, below)) },
    );
  };

  const openMenu = () => {
    if (disabled) return;
    buttonRef.current?.focus();
    placeMenu();
    setActive(selectedIndex >= 0 ? selectedIndex : options.findIndex((o) => !o.disabled));
    setOpen(true);
  };

  useEffect(() => {
    if (!open) return;
    const onMove = () => placeMenu();
    window.addEventListener("resize", onMove);
    window.addEventListener("scroll", onMove, true);
    return () => {
      window.removeEventListener("resize", onMove);
      window.removeEventListener("scroll", onMove, true);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, options.length]);

  const choose = (index: number) => {
    const option = options[index];
    if (disabled || !option || option.disabled) return;
    setInternal(option.value);
    setOpen(false);
    buttonRef.current?.focus();
    if (option.value !== current) {
      const target = { value: option.value } as HTMLSelectElement;
      onChange?.({ target, currentTarget: target } as ChangeEvent<HTMLSelectElement>);
    }
  };

  const move = (delta: number) => {
    if (!options.some((option) => !option.disabled)) {
      setActive(-1);
      return;
    }
    setActive((prev) => {
      const step = Math.sign(delta);
      let next =
        Math.abs(delta) > 1
          ? Math.max(0, Math.min(options.length - 1, prev + delta))
          : (prev + step + options.length) % options.length;
      while (options[next]?.disabled) {
        next += step;
        if (next < 0 || next >= options.length) {
          next = Math.abs(delta) > 1 ? (step > 0 ? options.length - 1 : 0) : (next + options.length) % options.length;
          while (options[next]?.disabled) next -= step;
          break;
        }
      }
      return next;
    });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.repeat && (event.key === "Enter" || event.key === " ")) {
      event.preventDefault();
      return;
    }
    if (!open) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(event.key)) {
        event.preventDefault();
        openMenu();
      }
      return;
    }
    switch (event.key) {
      case "ArrowDown": event.preventDefault(); move(1); break;
      case "ArrowUp": event.preventDefault(); move(-1); break;
      case "Home": event.preventDefault(); setActive(options.findIndex((o) => !o.disabled)); break;
      case "End": event.preventDefault(); { const rev = [...options].reverse().findIndex((o) => !o.disabled); setActive(rev < 0 ? -1 : options.length - 1 - rev); } break;
      case "Enter":
      case " ": event.preventDefault(); choose(active); break;
      case "Escape": event.preventDefault(); event.stopPropagation(); setOpen(false); break;
      case "PageDown": event.preventDefault(); move(8); break;
      case "PageUp": event.preventDefault(); move(-8); break;
      case "Tab": setOpen(false); break;
      default: {
        if (event.key.length !== 1 || event.ctrlKey || event.metaKey || event.altKey) break;
        const now = Date.now();
        typeahead.current = {
          text: now - typeahead.current.at > 700 ? event.key : typeahead.current.text + event.key,
          at: now,
        };
        const needle = typeahead.current.text.toLowerCase();
        const hit = options.findIndex(
          (option, index) => index > active && !option.disabled && option.text.toLowerCase().startsWith(needle),
        );
        const wrapped = hit >= 0 ? hit : options.findIndex((option) => !option.disabled && option.text.toLowerCase().startsWith(needle));
        if (wrapped >= 0) setActive(wrapped);
      }
    }
  };

  let lastGroup: string | undefined;
  return (
    <div ref={wrapRef} className={`relative inline-block ${className}`}>
      {name && <input type="hidden" name={name} value={current} />}
      <button
        ref={buttonRef}
        type="button"
        id={id}
        title={title}
        disabled={disabled}
        aria-label={ariaLabel}
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-activedescendant={open && active >= 0 ? `${listId}-${active}` : undefined}
        onBlur={onBlur as never}
        onFocus={onFocus as never}
        tabIndex={tabIndex}
        style={style}
        autoFocus={autoFocus}
        onClick={() => (open ? setOpen(false) : openMenu())}
        onKeyDown={onKeyDown}
        className={`flex h-8 w-full items-center justify-between gap-2 rounded-lg border bg-canvas ps-2.5 pe-2 text-start text-sm text-foreground outline-none transition-colors hover:border-muted/60 focus-visible:border-accent focus-visible:ring-2 focus-visible:ring-accent/60 disabled:pointer-events-none disabled:opacity-50 ${open ? "border-accent ring-2 ring-accent/60" : "border-border"}`}
      >
        <span className="min-w-0 truncate">{selected?.label ?? ""}</span>
        <Icon
          name="chevronDown"
          className={`size-3.5 shrink-0 text-muted transition-transform duration-150 motion-reduce:transition-none ${open ? "rotate-180" : ""}`}
        />
      </button>
      {open && menuPos && createPortal(
        <div
          ref={listRef}
          id={listId}
          role="listbox"
          aria-label={ariaLabel}
          style={{ left: menuPos.left, top: menuPos.top, bottom: menuPos.bottom, width: menuPos.width, maxHeight: menuPos.maxHeight }}
          className="fixed z-[70] overflow-y-auto rounded-xl border border-border bg-raised p-1 shadow-2xl"
        >
          {options.map((option, index) => {
            const groupHeader = option.group && option.group !== lastGroup ? option.group : null;
            lastGroup = option.group;
            const isSelected = index === selectedIndex;
            return (
              <div key={`${option.value}-${index}`}>
                {groupHeader && (
                  <div role="presentation" className="px-2.5 pt-2 pb-1 text-11 font-medium tracking-wide text-muted uppercase">
                    {groupHeader}
                  </div>
                )}
                <div
                  id={`${listId}-${index}`}
                  data-option-index={index}
                  role="option"
                  aria-selected={isSelected}
                  aria-disabled={option.disabled || undefined}
                  onPointerEnter={() => !option.disabled && setActive(index)}
                  onClick={(event) => { event.preventDefault(); event.stopPropagation(); choose(index); }}
                  className={`flex cursor-pointer items-center gap-2 rounded-md px-2.5 py-1.5 text-sm whitespace-nowrap ${
                    option.disabled
                      ? "cursor-default text-muted/50"
                      : index === active
                        ? "bg-active text-foreground"
                        : "text-soft"
                  } ${isSelected ? "font-medium text-foreground" : ""}`}
                >
                  <span className="grid size-4 shrink-0 place-items-center">
                    {isSelected && <Icon name="check" className="size-3.5 text-accent-text" strokeWidth={2.5} />}
                  </span>
                  <span className="min-w-0 truncate">{option.label}</span>
                </div>
              </div>
            );
          })}
          {options.length === 0 && <div className="px-2.5 py-1.5 text-sm text-muted">No options</div>}
        </div>,
        document.body,
      )}
    </div>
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

/**
 * Layout-matched loading placeholder. Decorative only: the surface that
 * renders skeletons owns the `aria-busy` region and the sr-only
 * "Loading…" status, so assistive tech hears one announcement, not a
 * pile of empty boxes. Size it with the same classes as the content it
 * stands in for (height/width), so rows do not shift when data lands.
 */
export function Skeleton({ className = "" }: { className?: string }) {
  return (
    <div
      aria-hidden="true"
      className={`animate-pulse rounded-md bg-raised motion-reduce:animate-none ${className}`}
    />
  );
}

/**
 * A failed load, stated as a failure — never as the empty state. The
 * message says what could not load in plain language (no raw server
 * string); Retry re-runs the same loader. `compact` is the inline
 * banner form for a surface that still has stale content to show.
 */
export function ErrorState({
  title,
  description,
  onRetry,
  compact = false,
}: {
  title: string;
  description?: string;
  onRetry?: () => void;
  compact?: boolean;
}) {
  return (
    <div
      role="alert"
      className={
        compact
          ? "flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-danger/40 bg-surface px-3 py-2 text-left"
          : "flex flex-col items-center justify-center px-6 py-10 text-center"
      }
    >
      <div className={compact ? "min-w-0 flex-1" : undefined}>
        <p className="text-sm font-medium text-foreground">{title}</p>
        {description && <p className="mt-0.5 text-sm text-muted">{description}</p>}
      </div>
      {onRetry && (
        <Button size="xs" variant="outline" onClick={onRetry} className={compact ? undefined : "mt-4"}>
          <Icon name="refresh" className="size-3.5" />
          Retry
        </Button>
      )}
    </div>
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
