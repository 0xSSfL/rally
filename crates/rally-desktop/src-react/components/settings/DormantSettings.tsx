/**
 * Settings → Dormant sweep (memory): hibernate sleeping surfaces.
 *
 * Owns no state of its own — preferences and the last-sweep record live in
 * lib/dormant.ts (own localStorage key, independent of lib/prefs.ts), and
 * the sweep itself runs in components/details.tsx. Mounted in the General
 * settings section (pages/SettingsSectionPage.tsx).
 */
import { useState, useSyncExternalStore } from "react";

import {
  DORMANT_MAX_IDLE_MINUTES,
  DORMANT_MIN_IDLE_MINUTES,
  getDormantPrefs,
  getLastDormantSweep,
  requestDormantSweepNow,
  setDormantPrefs,
  subscribeDormantPrefs,
  subscribeLastDormantSweep,
} from "../../lib/dormant";
import { Button, Card, Row, TextInput, Toggle } from "../ui";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function DormantSettings() {
  const prefs = useSyncExternalStore(
    subscribeDormantPrefs,
    getDormantPrefs,
    getDormantPrefs,
  );
  const lastSweep = useSyncExternalStore(
    subscribeLastDormantSweep,
    getLastDormantSweep,
    getLastDormantSweep,
  );
  // Local draft so typing "45" does not clamp the intermediate "4".
  const [minutesDraft, setMinutesDraft] = useState<string | null>(null);
  const [sweepRequested, setSweepRequested] = useState(false);

  const commitMinutes = () => {
    if (minutesDraft === null) return;
    const value = Number(minutesDraft);
    if (Number.isFinite(value) && minutesDraft.trim() !== "") {
      setDormantPrefs({ idleMinutes: value });
    }
    setMinutesDraft(null);
  };

  const heapDelta =
    lastSweep?.heapBeforeBytes !== undefined &&
    lastSweep.heapAfterBytes !== undefined
      ? lastSweep.heapBeforeBytes - lastSweep.heapAfterBytes
      : undefined;

  return (
    <Card
      title="Dormant sweep"
      description="Hibernate right-panel panes and terminal surfaces that have been sleeping, to give memory back. They wake on click and terminal shells keep running. The automatic sweep never closes the browser pane — audio playing inside it can't be detected from here. Sweep now can close it: the active page restores on wake, but inactive browser tabs and unsaved form state in pages are lost. A visible or focused pane, a running session, a pending permission or question, and playing audio are never swept."
    >
      <Row
        label="Sweep sleeping surfaces"
        hint="Unmount hidden panes and drop terminal xterms after they idle. Waking is automatic."
      >
        <Toggle
          checked={prefs.enabled}
          onChange={(enabled) => setDormantPrefs({ enabled })}
          label="Sweep sleeping surfaces"
        />
      </Row>
      <Row
        label="Idle before sweeping"
        hint={`Minutes a surface must stay hidden and unused (${DORMANT_MIN_IDLE_MINUTES}–${DORMANT_MAX_IDLE_MINUTES}).`}
      >
        <TextInput
          type="number"
          min={DORMANT_MIN_IDLE_MINUTES}
          max={DORMANT_MAX_IDLE_MINUTES}
          step={1}
          aria-label="Idle minutes before sweeping"
          className="w-20 text-right"
          value={minutesDraft ?? String(prefs.idleMinutes)}
          disabled={!prefs.enabled}
          onChange={(event) => setMinutesDraft(event.currentTarget.value)}
          onBlur={commitMinutes}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
          }}
        />
        <span className="text-sm text-muted">min</span>
      </Row>
      <Row
        label="Sweep now"
        hint={
          lastSweep
            ? `Last sweep ${new Date(lastSweep.at).toLocaleString()}: ${
                lastSweep.freed.length > 0
                  ? `hibernated ${lastSweep.freed.join(", ")}`
                  : "nothing was freed — nothing sleeping, or the safety rules blocked it"
              }${
                heapDelta !== undefined
                  ? ` · JS heap ${heapDelta >= 0 ? "−" : "+"}${formatBytes(Math.abs(heapDelta))} (excludes native browser guests)`
                  : " · JS heap unmeasured in this runtime"
              }.`
            : "No sweep yet this install. Manual sweep ignores the idle time, never the safety rules."
        }
      >
        <Button
          variant="secondary"
          onClick={() => {
            requestDormantSweepNow();
            setSweepRequested(true);
            window.setTimeout(() => setSweepRequested(false), 2000);
          }}
        >
          {sweepRequested ? "Sweeping…" : "Sweep now"}
        </Button>
      </Row>
    </Card>
  );
}
