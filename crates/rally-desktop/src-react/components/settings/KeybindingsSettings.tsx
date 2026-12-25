/**
 * Settings › Keybindings: every command rally listens for, with its
 * context (`when`), live search by name/id/chord/pressed combination, and
 * remapping for the commands that dispatch through lib/keymap's registry.
 * Rebinds persist on this device and apply immediately; conflicts with a
 * command whose context can co-occur are caught before saving, never
 * silently shadowed. Composer-owned keys are listed as fixed with the
 * reason, instead of offering a rebind that would do nothing.
 */
import { Link } from "@tanstack/react-router";
import {
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";

import {
  byGroup,
  composerBindings,
  conflictsFor,
  effectiveBindings,
  eventChord,
  filterKeybindings,
  findConflicts,
  formatChord,
  getOverrides,
  KEYMAP,
  resetAllOverrides,
  setOverride,
  subscribeOverrides,
  validateChord,
  type Keybinding,
  type KeyEventLike,
} from "../../lib/keymap";
import { useSubmitMode } from "../../lib/prefs";
import { Icon } from "../icons";
import { Badge, Button, Card, Kbd } from "../ui";

interface PendingConflict {
  entry: Keybinding;
  chord: string;
  conflicts: Keybinding[];
}

export function KeybindingsSettings() {
  const submitMode = useSubmitMode();
  const overrides = useSyncExternalStore(subscribeOverrides, getOverrides, getOverrides);
  const [query, setQuery] = useState("");
  const [pressed, setPressed] = useState<{ event: KeyEventLike; chord: string } | null>(null);
  const [capturing, setCapturing] = useState<Keybinding | null>(null);
  const [pending, setPending] = useState<PendingConflict | null>(null);
  const [notice, setNotice] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);

  const entries = effectiveBindings([...composerBindings(submitMode), ...KEYMAP], overrides);
  const filtered = filterKeybindings(entries, query, pressed?.event ?? null);
  const searching = query.trim().length > 0 || pressed !== null;
  const conflicts = findConflicts(entries);
  const overrideCount = Object.keys(overrides).length;

  const clear = () => {
    setQuery("");
    setPressed(null);
    inputRef.current?.focus();
  };

  // Rebind capture: the next combination pressed anywhere is the candidate.
  // Capture phase + stopPropagation so the shortcut being recorded does
  // not also fire (recording Ctrl+K must not open the palette).
  useEffect(() => {
    if (!capturing) return;
    const onKey = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.key === "Escape") {
        setCapturing(null);
        setNotice(`Rebind cancelled — ${capturing.label} keeps its shortcut.`);
        return;
      }
      const chord = eventChord(event);
      if (chord === null) return; // Bare modifier: still building.
      const problem = validateChord(chord, capturing.when);
      if (problem) {
        setNotice(problem);
        return;
      }
      const clashes = conflictsFor(entries, capturing.id, chord);
      setCapturing(null);
      if (clashes.length > 0) {
        setPending({ entry: capturing, chord, conflicts: clashes });
        setNotice("");
      } else {
        setOverride(capturing.id, chord);
        setNotice(`${capturing.label} is now ${formatChord(chord)}.`);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
    // entries identity changes every render; capturing is the real trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [capturing]);

  const onSearchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape" && searching) {
      event.preventDefault();
      event.stopPropagation();
      clear();
      return;
    }
    const chord = eventChord(event);
    if (chord === null) return;
    const special = [
      "Escape", "Enter", "Tab", "ArrowUp", "ArrowDown", "ArrowLeft",
      "ArrowRight", "Home", "End", "PageUp", "PageDown",
    ].includes(event.key);
    if (event.ctrlKey || event.metaKey || event.altKey || special) {
      event.preventDefault();
      event.stopPropagation();
      setPressed({
        event: {
          key: event.key,
          ctrlKey: event.ctrlKey,
          metaKey: event.metaKey,
          altKey: event.altKey,
          shiftKey: event.shiftKey,
        },
        chord,
      });
      return;
    }
    if (pressed) setPressed(null);
  };

  const resolvePending = (unbindConflicts: boolean) => {
    if (!pending) return;
    if (unbindConflicts) {
      for (const conflict of pending.conflicts) setOverride(conflict.id, null);
    }
    setOverride(pending.entry.id, pending.chord);
    setNotice(
      `${pending.entry.label} is now ${formatChord(pending.chord)}` +
        (unbindConflicts
          ? `; ${pending.conflicts.map((c) => c.label).join(", ")} unbound.`
          : "."),
    );
    setPending(null);
  };

  return (
    <Card
      title="Keyboard shortcuts"
      description="Every shortcut rally listens for, grouped by where it applies. Rebinds apply immediately and are saved on this device."
      actions={
        overrideCount > 0 ? (
          <Button
            size="xs"
            variant="ghost"
            onClick={() => {
              resetAllOverrides();
              setNotice("All shortcuts are back to their defaults.");
            }}
          >
            Reset all ({overrideCount})
          </Button>
        ) : undefined
      }
    >
      <p className="mb-3 text-sm text-muted">
        Commands marked Fixed are owned by the composer or a dialog; the send
        and new-line keys follow{" "}
        <Link
          to="/settings/$section"
          params={{ section: "chat" }}
          replace
          className="text-accent hover:underline"
        >
          Settings › Chat
        </Link>
        . Everything else can be rebound or unbound.
      </p>

      {capturing && (
        <div
          role="status"
          className="mb-3 flex flex-wrap items-center gap-2 rounded-lg border border-accent/40 bg-accent/10 px-3 py-2 text-sm text-foreground"
        >
          <span className="min-w-0 flex-1">
            Press the new shortcut for <strong>{capturing.label}</strong>… (Esc cancels)
          </span>
          <Button size="xs" variant="ghost" onClick={() => setCapturing(null)}>
            Cancel
          </Button>
        </div>
      )}

      {pending && (
        <div
          role="alert"
          className="mb-3 rounded-lg border border-warning/40 bg-warning/10 px-3 py-2 text-sm text-foreground"
        >
          <p>
            <Kbd>{formatChord(pending.chord)}</Kbd> already runs{" "}
            {pending.conflicts.map((conflict) => (
              <span key={conflict.id}>
                <strong>{conflict.label}</strong>
                {conflict.when ? ` (when: ${conflict.when})` : " (everywhere)"}{" "}
              </span>
            ))}
            — both could fire together.
          </p>
          <div className="mt-2 flex flex-wrap gap-2">
            {pending.conflicts.every((conflict) => conflict.remappable !== false) ? (
              <Button size="xs" onClick={() => resolvePending(true)}>
                Unbind {pending.conflicts.map((c) => c.label).join(", ")} and save
              </Button>
            ) : (
              <span className="text-muted">
                That command is fixed, so this chord cannot be reused here. Pick another.
              </span>
            )}
            <Button size="xs" variant="ghost" onClick={() => setPending(null)}>
              Keep current shortcuts
            </Button>
          </div>
        </div>
      )}

      {conflicts.length > 0 && !pending && (
        <p role="alert" className="mb-3 text-sm text-warning">
          Conflicting shortcuts:{" "}
          {conflicts
            .map(
              (conflict) =>
                `${formatChord(conflict.chord)} runs ${conflict.entries.map((e) => e.label).join(" and ")}`,
            )
            .join("; ")}
          . Rebind or unbind one of each pair.
        </p>
      )}

      <div className="mb-1 flex items-center gap-2 rounded-lg border border-border bg-canvas px-2.5 focus-within:border-accent focus-within:ring-1 focus-within:ring-accent">
        <Icon name="search" className="size-4 shrink-0 text-muted" />
        <input
          ref={inputRef}
          value={query}
          onChange={(event) => setQuery(event.currentTarget.value)}
          onKeyDown={onSearchKeyDown}
          placeholder="Search by name, command id, context, or press a combination…"
          aria-label="Search shortcuts"
          className="h-9 min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted"
        />
        {pressed && <Kbd>{formatChord(pressed.chord)}</Kbd>}
        {searching && (
          <Button size="xs" variant="ghost" onClick={clear}>
            Clear
          </Button>
        )}
      </div>
      <p className="mb-3 text-11 text-muted">
        Type to search, or press a combination like {formatChord("mod+k")} to
        find what it does. Esc clears the search.
      </p>
      <p aria-live="polite" className="sr-only">
        {filtered.length} shortcut{filtered.length === 1 ? "" : "s"} shown
      </p>
      {notice && (
        <p role="status" className="mb-3 text-sm text-muted">
          {notice}
        </p>
      )}

      {filtered.length === 0 ? (
        <div className="py-6 text-center">
          <p className="text-sm text-muted">
            No shortcut matches
            {pressed ? (
              <>
                {" "}
                <Kbd>{formatChord(pressed.chord)}</Kbd>
              </>
            ) : null}
            {query.trim() ? <> “{query.trim()}”</> : null}.
          </p>
          <Button size="xs" variant="ghost" onClick={clear} className="mt-2">
            Clear search
          </Button>
        </div>
      ) : (
        <div className="space-y-4">
          {byGroup(filtered).map(({ group, entries: groupEntries }) => (
            <section key={group}>
              <h3 className="mb-1 text-11 font-medium uppercase tracking-wide text-muted">
                {group}
              </h3>
              {groupEntries.map((entry) => {
                const overridden = entry.id in overrides;
                const fixed = entry.remappable === false;
                return (
                  <div
                    key={entry.id}
                    className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border py-2 last:border-0"
                  >
                    <div className="min-w-48 flex-1">
                      <p className="text-sm text-foreground">{entry.label}</p>
                      <p className="text-11 text-muted">
                        <code dir="ltr" className="bidi-isolate font-mono">{entry.id}</code>
                        {" · when: "}
                        {entry.when ?? "everywhere"}
                        {entry.description ? ` — ${entry.description}` : ""}
                        {fixed && entry.fixedReason ? ` ${entry.fixedReason}` : ""}
                      </p>
                    </div>
                    {overridden && <Badge tone="accent">Custom</Badge>}
                    {entry.chord ? (
                      <Kbd>{formatChord(entry.chord)}</Kbd>
                    ) : (
                      <Badge tone="muted">Unbound</Badge>
                    )}
                    {fixed ? (
                      <Badge tone="muted">Fixed</Badge>
                    ) : (
                      <span className="flex shrink-0 items-center gap-1">
                        <Button
                          size="xs"
                          variant="ghost"
                          aria-label={`Rebind ${entry.label}`}
                          onClick={() => {
                            setPending(null);
                            setNotice("");
                            setCapturing(entry);
                          }}
                        >
                          Rebind
                        </Button>
                        {entry.chord && (
                          <Button
                            size="xs"
                            variant="ghost"
                            aria-label={`Unbind ${entry.label}`}
                            onClick={() => {
                              setOverride(entry.id, null);
                              setNotice(`${entry.label} unbound.`);
                            }}
                          >
                            Unbind
                          </Button>
                        )}
                        {overridden && (
                          <Button
                            size="xs"
                            variant="ghost"
                            aria-label={`Reset ${entry.label} to default`}
                            onClick={() => {
                              setOverride(entry.id, undefined);
                              setNotice(`${entry.label} is back to its default.`);
                            }}
                          >
                            Reset
                          </Button>
                        )}
                      </span>
                    )}
                  </div>
                );
              })}
            </section>
          ))}
        </div>
      )}
    </Card>
  );
}
