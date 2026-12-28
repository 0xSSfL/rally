import { Button, Card, Row, Toggle } from "../ui";
import {
  setNotificationPrivacy,
  setPref,
  useNotificationPrivacy,
  usePrefs,
} from "../../lib/prefs";
import { previewSound } from "../../lib/sounds";

/**
 * The one Notifications settings page: in-app toasts, desktop (OS)
 * notices, completion alerts, message-preview privacy, and every sound
 * control (master, volume, per-event, preview) together. Nothing
 * notification-related lives in General any more.
 *
 * Stored preferences are unchanged (`rally.prefs` keys + the separate
 * `rally.notificationPrivacy` key), so existing choices carry over with
 * no migration.
 */
export function NotificationsSettings() {
  const prefs = usePrefs();
  const notificationPrivacy = useNotificationPrivacy();

  return (
    // Two distinct cards with a clear gap between them: the settings
    // page spaces its card entries, but this component is one entry
    // holding both cards, so the separation lives here.
    <div className="flex flex-col gap-6">
      <Card
        title="Notifications"
        description="Toasts inside rally, and a desktop notice from your OS when the window is unfocused."
      >
        <Row
          label="In-app notifications"
          hint="Toast (and desktop notice when unfocused) when an agent needs input."
        >
          <Toggle
            label="In-app notifications"
            checked={prefs.notifications}
            onChange={(value) => setPref("notifications", value)}
          />
        </Row>
        <Row
          label="Completion alerts"
          hint={
            prefs.notifications
              ? "Notify when a thread finishes work."
              : "Needs in-app notifications to be on."
          }
        >
          <Toggle
            label="Completion alerts"
            checked={prefs.completionAlerts}
            onChange={(value) => setPref("completionAlerts", value)}
          />
        </Row>
        <Row
          label="Hide message previews in notifications"
          hint={
            prefs.notifications
              ? "Notifications still say a reply arrived, but without showing its text — so message text stays off your lock screen and out of pop-ups other people might see."
              : "Needs in-app notifications to be on. When they are, notifications say a reply arrived without showing its text."
          }
        >
          <Toggle
            label="Hide message previews in notifications"
            checked={notificationPrivacy}
            onChange={(value) => setNotificationPrivacy(value)}
          />
        </Row>
      </Card>
      <Card
        title="Sounds"
        description="Short generated tones for agent events. Independent of notifications above — sounds can play with toasts off."
      >
        <Row label="Sounds" hint="Master switch for all notification sounds.">
          <Toggle
            label="Sounds"
            checked={prefs.sounds}
            onChange={(value) => setPref("sounds", value)}
          />
        </Row>
        <Row
          label="Volume"
          hint="Preview plays even when a sound is toggled off, at this volume."
        >
          <input
            type="range"
            min={0}
            max={100}
            step={5}
            value={Math.round(prefs.soundVolume * 100)}
            aria-label="Sound volume"
            className="w-36 accent-[var(--color-accent)]"
            onChange={(event) =>
              setPref("soundVolume", Number(event.currentTarget.value) / 100)
            }
          />
          <span className="w-10 text-right text-sm text-muted">
            {Math.round(prefs.soundVolume * 100)}%
          </span>
        </Row>
        {(
          [
            ["done", "soundDone", "Turn finished", "When a thread finishes work."],
            ["error", "soundError", "Error", "When a turn fails."],
            [
              "approval",
              "soundApproval",
              "Approval needed",
              "When a permission request or a question blocks work waiting for your answer.",
            ],
            // No Message row: there is no incoming-message event to
            // wire it to yet. The soundMessage pref stays for compat.
          ] as const
        ).map(([kind, pref, label, hint]) => (
          <Row key={kind} label={label} hint={prefs.sounds ? hint : "Needs sounds to be on."}>
            <Button
              variant="ghost"
              aria-label={`Preview ${label.toLowerCase()} sound`}
              onClick={() => void previewSound(kind, prefs)}
            >
              Preview
            </Button>
            <Toggle
              label={`${label} sound`}
              checked={prefs[pref]}
              onChange={(value) => setPref(pref, value)}
            />
          </Row>
        ))}
      </Card>
    </div>
  );
}
