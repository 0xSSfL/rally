/**
 * The composer's suggestion popover: a compact, scrollable list anchored just
 * above the textarea for `/` commands, `@` mentions and `$` skills.
 *
 * Purely presentational: the Composer owns the draft, the caret and the
 * keyboard, and passes the filtered items down. A menu can arrive flat
 * (`items`) or grouped (`sections`); sections exist for `@`, where project
 * files lead and the agent/skill catalogs follow.
 */
import { Icon, type IconName } from "./icons";

export type SuggestionKind = "command" | "mention" | "skill";

export interface Suggestion {
  /** Stable key; also the command name or mention value. */
  id: string;
  /** Text shown in the row, e.g. `/new` or `build`. */
  label: string;
  /** One-line explanation shown on the right. */
  hint?: string;
  icon: IconName;
  kind: SuggestionKind;
  /** Text inserted after the trigger; defaults to `label`. */
  insert?: string;
}

export interface SuggestionSection {
  id: string;
  title: string;
  items: Suggestion[];
}

export function Suggestions({
  title,
  trigger,
  items,
  sections,
  status,
  activeIndex,
  loading,
  onAccept,
  onHover,
}: {
  title: string;
  /** The character that opened the menu (`@`, `/`, `$`). */
  trigger?: string;
  /** Flat list; ignored when `sections` is given. */
  items?: Suggestion[];
  /** Grouped list, rendered with a small header per group. */
  sections?: SuggestionSection[];
  /** One muted line under the list: result count, hint or error. */
  status?: string;
  activeIndex: number;
  loading: boolean;
  onAccept: (item: Suggestion) => void;
  onHover: (index: number) => void;
}) {
  const groups: SuggestionSection[] = sections ?? [{ id: "all", title, items: items ?? [] }];
  const rows = groups.flatMap((group) => group.items);
  // Each row keeps its position in the flattened list for keyboard highlight.
  const rowIndex = (item: Suggestion) => rows.indexOf(item);

  return (
    <div className="absolute inset-x-0 bottom-full z-30 mb-1.5 overflow-hidden rounded-lg border border-border bg-raised shadow-xl">
      <div className="flex items-center gap-2 border-b border-border px-2.5 py-1.5">
        <span className="text-3xs font-medium uppercase tracking-wide text-muted">{title}</span>
        {trigger && <span className="text-3xs text-muted">{trigger}</span>}
        <span className="ml-auto text-3xs text-muted">↑↓ · ↵</span>
      </div>
      <div
        role="listbox"
        aria-label={title}
        aria-busy={loading}
        className="max-h-56 overflow-y-auto p-1"
      >
        {loading && <p className="px-2 py-2 text-2xs text-muted">Loading…</p>}
        {groups.map((group, groupIndex) => (
          <div key={group.id}>
            {sections && group.items.length > 0 && (
              <p
                className={`px-2 pb-0.5 pt-1 text-3xs font-medium uppercase tracking-wide text-muted ${
                  groupIndex > 0 ? "mt-1 border-t border-border/60" : ""
                }`}
              >
                {group.title}
              </p>
            )}
            {group.items.map((item) => {
              const index = rowIndex(item);
              return (
                <button
                  key={`${item.kind}:${item.id}`}
                  type="button"
                  role="option"
                  aria-selected={index === activeIndex}
                  onMouseDown={(event) => event.preventDefault()}
                  onMouseEnter={() => onHover(index)}
                  onClick={() => onAccept(item)}
                  className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left outline-none ${
                    index === activeIndex
                      ? "bg-accent/15 text-accent"
                      : "text-foreground hover:bg-surface"
                  }`}
                >
                  <Icon name={item.icon} className="size-3.5 shrink-0 opacity-70" />
                  <span className="min-w-0 shrink truncate text-xs">{item.label}</span>
                  {item.hint && (
                    <span className="ml-auto min-w-0 truncate text-3xs text-muted">
                      {item.hint}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        ))}
        {!loading && rows.length === 0 && (
          <p className="px-2 py-2 text-2xs text-muted">No matches</p>
        )}
      </div>
      {status && (
        <p className="border-t border-border/60 px-2.5 py-1 text-3xs text-muted">{status}</p>
      )}
    </div>
  );
}
