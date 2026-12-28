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
  DORMANT_MAX_WARM_PANES,
  DORMANT_MAX_WARM_TERMINALS,
  DORMANT_MIN_IDLE_MINUTES,
  DORMANT_MIN_WARM_CAP,
  DORMANT_PRESSURE_IDLE_MINUTES,
  assessMemoryPressure,
  getDormantPrefs,
  getLastDormantSweep,
  memoryPressureSignals,
  peekMemoryPressure,
  requestDormantSweepNow,
  setDormantPrefs,
  subscribeDormantPrefs,
  subscribeLastDormantSweep,
  type DormantPrefs,
} from "../../lib/dormant";
import { Button, Card, Row, TextInput, Toggle } from "../ui";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

/** Number setting with a local draft, so typing "45" does not clamp "4". */
function NumberRow({
  label,
  hint,
  unit,
  value,
  min,
  max,
  disabled,
  onCommit,
}: {
  label: string;
  hint: string;
  unit?: string;
  value: number;
  min: number;
  max: number;
  disabled?: boolean;
  onCommit: (value: number) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const commit = () => {
    if (draft === null) return;
    const parsed = Number(draft);
    if (Number.isFinite(parsed) && draft.trim() !== "") onCommit(parsed);
    setDraft(null);
  };
  return (
    <Row label={label} hint={hint}>
      <TextInput
        type="number"
        min={min}
        max={max}
        step={1}
        aria-label={label}
        className="w-20 text-right"
        value={draft ?? String(value)}
        disabled={disabled}
        onChange={(event) => setDraft(event.currentTarget.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter") event.currentTarget.blur();
        }}
      />
      {unit ? <span className="text-sm text-muted">{unit}</span> : null}
    </Row>
  );
}

/** What the pressure tier can actually measure in this runtime, honestly. */
function pressureHint(prefs: DormantPrefs): string {
  const base = `Under high measured memory pressure, sweep after ${DORMANT_PRESSURE_IDLE_MINUTES} idle minutes instead (least recently used first).`;
  if (!prefs.memoryPressureEnabled) return base;
  const signals = memoryPressureSignals();
  const level = assessMemoryPressure(signals, peekMemoryPressure());
  const measured: string[] = [];
  if (
    signals.heapUsedBytes !== undefined &&
    signals.heapLimitBytes !== undefined &&
    signals.heapLimitBytes > 0
  ) {
    measured.push(
      `JS heap ${formatBytes(signals.heapUsedBytes)} of ${formatBytes(signals.heapLimitBytes)} (${Math.round((signals.heapUsedBytes / signals.heapLimitBytes) * 100)}%)`,
    );
  }
  if (signals.deviceMemoryGb !== undefined) {
    measured.push(`device memory ~${signals.deviceMemoryGb} GB`);
  }
  if (measured.length === 0) {
    return `${base} This runtime exposes no heap or device-memory signal, so the tier stays off until it does.`;
  }
  return `${base} Right now: ${measured.join(" · ")} — pressure ${level}.`;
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
  const [sweepRequested, setSweepRequested] = useState(false);

  const heapDelta =
    lastSweep?.heapBeforeBytes !== undefined &&
    lastSweep.heapAfterBytes !== undefined
      ? lastSweep.heapBeforeBytes - lastSweep.heapAfterBytes
      : undefined;

  return (
    <Card
      title="Dormant sweep"
      description="Hibernate right-panel panes and terminal surfaces that have been sleeping, to give memory back. They wake on click and terminal shells keep running. Beyond the warm caps below, the least recently used surfaces hibernate even before the idle time. The automatic sweep never closes the browser pane — audio playing inside it can't be detected from here. Sweep now can close it: the active page restores on wake, but inactive browser tabs and unsaved form state in pages are lost. A visible or focused pane, a running session, a pending permission or question, and playing audio are never swept."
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
      <NumberRow
        label="Idle before sweeping"
        hint={`Minutes a surface must stay hidden and unused (${DORMANT_MIN_IDLE_MINUTES}–${DORMANT_MAX_IDLE_MINUTES}).`}
        unit="min"
        value={prefs.idleMinutes}
        min={DORMANT_MIN_IDLE_MINUTES}
        max={DORMANT_MAX_IDLE_MINUTES}
        disabled={!prefs.enabled}
        onCommit={(idleMinutes) => setDormantPrefs({ idleMinutes })}
      />
      <NumberRow
        label="Max warm panes"
        hint={`Right-panel panes kept mounted at most (${DORMANT_MIN_WARM_CAP}–${DORMANT_MAX_WARM_PANES}); least recently used beyond this hibernate first. The browser pane counts but is never auto-swept.`}
        value={prefs.maxWarmPanes}
        min={DORMANT_MIN_WARM_CAP}
        max={DORMANT_MAX_WARM_PANES}
        disabled={!prefs.enabled}
        onCommit={(maxWarmPanes) => setDormantPrefs({ maxWarmPanes })}
      />
      <NumberRow
        label="Max warm terminals"
        hint={`Terminal surfaces kept alive at most (${DORMANT_MIN_WARM_CAP}–${DORMANT_MAX_WARM_TERMINALS}); shells keep running server-side and replay on wake.`}
        value={prefs.maxWarmTerminals}
        min={DORMANT_MIN_WARM_CAP}
        max={DORMANT_MAX_WARM_TERMINALS}
        disabled={!prefs.enabled}
        onCommit={(maxWarmTerminals) => setDormantPrefs({ maxWarmTerminals })}
      />
      <Row label="Memory-pressure sweep" hint={pressureHint(prefs)}>
        <Toggle
          checked={prefs.memoryPressureEnabled}
          onChange={(memoryPressureEnabled) =>
            setDormantPrefs({ memoryPressureEnabled })
          }
          label="Memory-pressure sweep"
        />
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
            : "No sweep yet this install. Manual sweep ignores the idle time and caps, never the safety rules."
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
