import { Link, Outlet, useLocation } from "@tanstack/react-router";
import { useMemo, useState } from "react";

import { Composer, Hero } from "../components/chat";
import { Icon } from "../components/icons";
import { SettingsModal, useCloseSettings } from "../components/SettingsModal";
import { Button } from "../components/ui";
import { applyFontSize } from "../lib/fontSize";
import { resetPrefs } from "../lib/prefs";
import { SETTINGS_GROUPS, SETTINGS_SECTIONS, sectionLabel } from "../lib/settings";
import { resetAppearance } from "../lib/appearance";

export default function SettingsLayoutPage() {
  const location = useLocation();
  const close = useCloseSettings();
  const [query, setQuery] = useState("");
  const [confirmRestore, setConfirmRestore] = useState(false);
  const activeSlug = location.pathname.split("/")[2] ?? "general";

  const sections = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return needle.length === 0
      ? SETTINGS_SECTIONS
      : SETTINGS_SECTIONS.filter((section) => section.label.toLowerCase().includes(needle));
  }, [query]);

  return (
    <>
      {/* Keep the conversation painted behind the modal so the blurred backdrop
          reads as settings floating over the chat instead of a page swap. */}
      <div
        aria-hidden="true"
        inert
        className="pointer-events-none flex min-h-0 min-w-0 flex-1 select-none flex-col overflow-hidden bg-canvas"
      >
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-8 px-6">
          <Hero />
          <Composer onSend={() => {}} models={[]} voiceEnabled={false} />
        </div>
      </div>

      <SettingsModal>
        <div className="flex min-h-0 min-w-0 flex-1">
          <nav
            aria-label="Settings sections"
            className="flex w-60 shrink-0 flex-col border-r border-sidebar-border bg-sidebar"
          >
            {/* Back affordance first, at the top where eyes land — it used to
                sit at the very bottom under the section list. Esc also closes
                (SettingsModal), shown as a hint. */}
            <div className="shrink-0 border-b border-sidebar-border p-2 pb-1">
              <button
                type="button"
                onClick={close}
                title="Back to threads (Esc)"
                className="flex h-8 w-full items-center gap-2 rounded-md px-2 text-sm font-medium text-sidebar-foreground outline-none hover:bg-sidebar-row-hover"
              >
                <Icon name="arrowLeft" className="size-4 shrink-0" />
                <span className="truncate">Back to threads</span>
                <kbd className="ms-auto rounded border border-sidebar-border px-1 text-3xs text-sidebar-muted-foreground">
                  Esc
                </kbd>
              </button>
            </div>
            <div className="flex h-12 shrink-0 items-center gap-2 border-b border-sidebar-border px-3">
              <Icon name="search" className="size-4 shrink-0 text-sidebar-muted-foreground" />
              <input
                value={query}
                onChange={(event) => setQuery(event.currentTarget.value)}
                placeholder="Search settings..."
                aria-label="Search settings"
                className="h-8 min-w-0 flex-1 bg-transparent text-sm text-sidebar-foreground outline-none placeholder:text-sidebar-muted-foreground"
              />
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto p-2">
              {SETTINGS_GROUPS.map((group) => {
                const items = sections.filter((section) => section.group === group);
                if (items.length === 0) return null;
                return (
                  <div key={group} className="mb-4">
                    <h3 className="px-2 pb-1 text-sm font-medium text-sidebar-muted-foreground/80">
                      {group}
                    </h3>
                    <div className="flex flex-col gap-0.5">
                      {items.map((section) => (
                        <Link
                          key={section.slug}
                          to="/settings/$section"
                          params={{ section: section.slug }}
                          replace
                          className={`flex h-8 items-center gap-2 rounded-md px-2 text-sm outline-none ${
                            activeSlug === section.slug
                              ? "bg-sidebar-row-active text-sidebar-foreground"
                              : "text-sidebar-muted-foreground/75 hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
                          }`}
                        >
                          <Icon name={section.icon} className="size-4 shrink-0" />
                          <span className="truncate">{section.label}</span>
                        </Link>
                      ))}
                    </div>
                  </div>
                );
              })}
              {sections.length === 0 && (
                <p className="px-2 py-6 text-center text-sm text-muted">No settings found</p>
              )}
            </div>
            <div className="shrink-0 border-t border-sidebar-border p-2">
              <div className="flex items-center gap-2 px-2 py-1 text-xs text-sidebar-muted-foreground/70">
                <span className="size-1.5 shrink-0 rounded-full bg-muted" />
                <span className="truncate">Local device · settings saved here</span>
              </div>
            </div>
          </nav>

          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
            <header className="flex h-12 shrink-0 items-center gap-3 border-b border-border ps-5 pe-2">
              <nav aria-label="Breadcrumb" className="text-sm text-muted">
                Settings / <span className="text-foreground">{sectionLabel(activeSlug)}</span>
              </nav>
              <div className="ms-auto flex shrink-0 items-center gap-1">
                {confirmRestore ? (
                  <>
                    <span className="text-xs text-muted">Reset all device preferences?</span>
                    <Button variant="ghost" size="xs" onClick={() => setConfirmRestore(false)}>
                      Cancel
                    </Button>
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => {
                        // Reset every device-local preference, not just theme/zoom:
                        // resetPrefs also stops follow-system-theme/reduce-motion.
                        resetPrefs();
                        applyFontSize("medium");
                        resetAppearance();
                        setConfirmRestore(false);
                      }}
                      aria-label="Confirm restore device defaults"
                    >
                      Restore
                    </Button>
                  </>
                ) : (
                  <Button
                    variant="ghost"
                    size="xs"
                    onClick={() => setConfirmRestore(true)}
                    aria-label="Restore device defaults"
                  >
                    <Icon name="refresh" className="size-3.5" />
                    <span className="hidden sm:inline">Restore device defaults</span>
                  </Button>
                )}
              </div>
            </header>
            <div className="min-h-0 flex-1 overflow-y-auto p-6">
              <Outlet />
            </div>
          </div>
        </div>
      </SettingsModal>
    </>
  );
}
