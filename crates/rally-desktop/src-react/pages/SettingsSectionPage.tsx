import { Link, useParams } from "@tanstack/react-router";
import { useEffect, useState, type ReactNode } from "react";

import { Icon } from "../components/icons";
import { Badge, Button, Card, Kbd, Row, Select, Toggle } from "../components/ui";
import {
  displayServerUrl,
  getInfo,
  listModels,
  listProjects,
  listProviders,
  listSessions,
} from "../lib/api";
import {
  applyFontSize,
  currentFontSize,
  FONT_SIZE_EVENT,
  FONT_SIZES,
  type FontSize,
} from "../lib/fontSize";
import { useRemote } from "../lib/hooks";
import { byGroup, formatChord } from "../lib/keymap";
import { sectionLabel } from "../lib/settings";
import { applyTheme, currentTheme } from "../lib/theme";

export default function SettingsSectionPage() {
  const { section } = useParams({ from: "/settings/$section" });
  const label = sectionLabel(section);
  const [toggles, setToggles] = useState<Record<string, boolean>>({});
  const [status, setStatus] = useState("");
  const [light, setLight] = useState(() => currentTheme() === "light");
  const [fontSize, setFontSize] = useState<FontSize>(() => currentFontSize());

  // Keep the select in sync when the size is changed from the command palette.
  useEffect(() => {
    const sync = () => setFontSize(currentFontSize());
    window.addEventListener(FONT_SIZE_EVENT, sync);
    return () => window.removeEventListener(FONT_SIZE_EVENT, sync);
  }, []);

  const { data: providers } = useRemote(listProviders, [], [section]);
  const { data: sessions } = useRemote(listSessions, [], [section]);
  const { data: models } = useRemote(listModels, [], [section]);
  const { data: projects } = useRemote(listProjects, [], [section]);
  const { data: info } = useRemote(getInfo, {}, [section]);
  const { data: serverUrl } = useRemote(displayServerUrl, "—", [section]);

  const set = (key: string, value: boolean) =>
    setToggles((current) => ({ ...current, [key]: value }));

  const toggle = (key: string, value: boolean) => {
    set(key, value);
    setStatus(`${key} ${value ? "enabled" : "disabled"}.`);
  };

  const connectionCard = (
    <Card title="Connection" description="Where this client sends its requests.">
      <Row label="Server URL" hint="Credentials are always masked.">
        <code className="rounded bg-canvas px-2 py-1 text-11 text-muted">{serverUrl}</code>
      </Row>
      <Row label="Server version" hint="Reported by the running rally server.">
        <Badge tone="muted">{info.version ?? "unknown"}</Badge>
      </Row>
      <Row label="Automatic updates" hint="Check for new builds on launch.">
        <Toggle label="Automatic updates" checked={toggles.updates ?? true} onChange={(v) => toggle("Automatic updates", v)} />
      </Row>
    </Card>
  );

  const cards: ReactNode[] = [];

  switch (section) {
    case "general":
      cards.push(
        <Card title="Notifications" description="Choose what rally tells you about.">
          <Row label="In-app notifications" hint="Show a notice when an agent needs input.">
            <Toggle label="In-app notifications" checked={toggles.inApp ?? true} onChange={(v) => toggle("In-app notifications", v)} />
          </Row>
          <Row label="Completion alerts" hint="Notify when a thread finishes work.">
            <Toggle label="Completion alerts" checked={toggles.completion ?? true} onChange={(v) => toggle("Completion alerts", v)} />
          </Row>
          <Row label="Sound effects">
            <Toggle label="Sound effects" checked={toggles.sound ?? false} onChange={(v) => toggle("Sound effects", v)} />
          </Row>
        </Card>,
        <Card title="Sidebar" description="How the thread list looks and sorts.">
          <Row label="Show sidebar">
            <Toggle label="Show sidebar" checked={toggles.sidebar ?? true} onChange={(v) => toggle("Show sidebar", v)} />
          </Row>
          <Row label="Working shelf" hint="Group active threads separately.">
            <Toggle label="Working shelf" checked={toggles.working ?? true} onChange={(v) => toggle("Working shelf", v)} />
          </Row>
          <Row label="Thread sort order">
            <Select defaultValue="recent" aria-label="Thread sort order">
              <option value="recent">Most recent</option>
              <option value="name">Name</option>
              <option value="status">Status</option>
            </Select>
          </Row>
        </Card>,
        <Card title="Confirmations" description="Dialogs that ask before acting.">
          <Row label="Before deleting a thread" hint="Ask for confirmation on delete.">
            <Toggle label="Before deleting a thread" checked={toggles.confirmDelete ?? true} onChange={(v) => toggle("Before deleting a thread", v)} />
          </Row>
          <Row label="Before archiving a thread">
            <Toggle label="Before archiving a thread" checked={toggles.confirmArchive ?? false} onChange={(v) => toggle("Before archiving a thread", v)} />
          </Row>
        </Card>,
        connectionCard,
      );
      break;

    case "appearance":
      cards.push(
        <Card title="Theme" description="Switch between the light and dark palettes.">
          <Row label="Light theme" hint="Applies html[data-theme] across the app.">
            <Toggle
              label="Light theme"
              checked={light}
              onChange={(value) => {
                setLight(value);
                applyTheme(value ? "light" : "dark");
                setStatus(`${value ? "Light" : "Dark"} theme applied.`);
              }}
            />
          </Row>
          <Row label="Follow system theme">
            <Toggle label="Follow system theme" checked={toggles.system ?? false} onChange={(v) => toggle("Follow system theme", v)} />
          </Row>
          <Row label="Reduce motion">
            <Toggle label="Reduce motion" checked={toggles.motion ?? false} onChange={(v) => toggle("Reduce motion", v)} />
          </Row>
        </Card>,
        <Card title="App zoom" description="Scale the entire workspace, not just text.">
          <Row label="App zoom" hint="Saved on this device.">
            <Select
              value={fontSize}
              onChange={(event) => {
                const next = event.currentTarget.value as FontSize;
                setFontSize(next);
                applyFontSize(next);
                setStatus(`App zoom set to ${FONT_SIZES.find((size) => size.value === next)?.label ?? next}.`);
              }}
              aria-label="App zoom"
            >
              {FONT_SIZES.map((size) => (
                <option key={size.value} value={size.value}>{size.label}</option>
              ))}
            </Select>
          </Row>
        </Card>,
      );
      break;

    case "chat":
      cards.push(
        <Card title="Chat" description="How prompts and replies are shown.">
          <Row label="Send with Enter" hint="Shift+Enter inserts a newline.">
            <Toggle label="Send with Enter" checked={toggles.enter ?? true} onChange={(v) => toggle("Send with Enter", v)} />
          </Row>
          <Row label="Show reasoning">
            <Toggle label="Show reasoning" checked={toggles.reasoning ?? false} onChange={(v) => toggle("Show reasoning", v)} />
          </Row>
          <Row label="Default model">
            <Select defaultValue="" aria-label="Default model">
              <option value="">Server default</option>
              {models.slice(0, 12).map((model) => (
                <option key={model.id} value={model.id}>{model.name ?? model.id}</option>
              ))}
            </Select>
          </Row>
        </Card>,
      );
      break;

    case "keybindings":
      cards.push(
        <Card
          title="Keyboard shortcuts"
          description="Every shortcut rally listens for, grouped by where it applies."
        >
          <p className="mb-3 text-sm text-muted">
            Shortcuts are fixed for now: this page is a reference, not a remapping editor.
          </p>
          <div className="space-y-4">
            {byGroup().map(({ group, entries }) => (
              <section key={group}>
                <h3 className="mb-1 text-11 font-medium uppercase tracking-wide text-muted">
                  {group}
                </h3>
                {entries.map((entry) => (
                  <Row key={entry.id} label={entry.label} hint={entry.description}>
                    <Kbd>{formatChord(entry.chord)}</Kbd>
                  </Row>
                ))}
              </section>
            ))}
          </div>
        </Card>,
      );
      break;

    case "providers":
      cards.push(
        <Card
          title="Providers"
          description="Agent runtimes available to rally."
          actions={<Button size="xs" variant="primary" onClick={() => setStatus("Provider setup opens in the backend configuration.")}>Add provider</Button>}
        >
          {providers.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">No providers reported by the server.</p>
          ) : (
            <div className="flex flex-col divide-y divide-border">
              {providers.map((provider) => (
                <div key={provider.id} className="flex items-center gap-3 py-2">
                  <Icon name="bot" className="size-4 text-muted" />
                  <span className="min-w-0 flex-1 truncate text-sm text-foreground">{provider.name ?? provider.id}</span>
                  <Badge tone="muted">{provider.id}</Badge>
                </div>
              ))}
            </div>
          )}
        </Card>,
      );
      break;

    case "threads":
      cards.push(
        <Card title="Threads" description="Recent conversations from the server.">
          {sessions.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">No threads yet.</p>
          ) : (
            <div className="flex flex-col divide-y divide-border">
              {sessions.slice(0, 8).map((session) => (
                <Link key={session.id} to="/thread/$id" params={{ id: session.id }} className="flex items-center gap-3 py-2 text-sm text-foreground hover:text-accent">
                  <Icon name="chat" className="size-4 text-muted" />
                  <span className="min-w-0 flex-1 truncate">{session.title ?? "Untitled thread"}</span>
                  <Icon name="chevronRight" className="size-3 text-muted" />
                </Link>
              ))}
            </div>
          )}
        </Card>,
      );
      break;

    case "projects":
      cards.push(
        <Card title="Projects" description="Workspaces known to the server.">
          {projects.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">No projects registered.</p>
          ) : (
            <div className="flex flex-col divide-y divide-border">
              {projects.map((project) => (
                <div key={project.id} className="flex items-center gap-3 py-2">
                  <Icon name="folder" className="size-4 text-muted" />
                  <span className="min-w-0 flex-1 truncate text-sm text-foreground">{project.name ?? project.worktree ?? project.id}</span>
                  <span className="truncate text-11 text-muted" title={project.worktree}>{project.worktree}</span>
                </div>
              ))}
            </div>
          )}
        </Card>,
      );
      break;

    case "about":
      cards.push(
        connectionCard,
        <Card title="About rally" description="Build information.">
          <Row label="Application"><span className="text-sm text-foreground">rally.</span></Row>
          <Row label="Hostname"><span className="text-sm text-foreground">{info.hostname ?? "unknown"}</span></Row>
          <Row label="Process ID"><span className="text-sm text-foreground">{info.pid ?? "—"}</span></Row>
          <Row label="Details"><Link to="/about" className="text-sm text-accent hover:underline">Open About</Link></Row>
        </Card>,
      );
      break;

    default:
      cards.push(
        <Card title={label} description={`Options for ${label.toLowerCase()}.`}>
          <Row label="Enabled" hint={`Turn ${label.toLowerCase()} on or off for this device.`}>
            <Toggle label={`Enable ${label}`} checked={toggles.enabled ?? true} onChange={(v) => toggle(`${label} enabled`, v)} />
          </Row>
          <Row label="Show in sidebar">
            <Toggle label="Show in sidebar" checked={toggles.sidebar ?? true} onChange={(v) => toggle("Show in sidebar", v)} />
          </Row>
        </Card>,
      );
  }

  return (
    <div className="mx-auto max-w-3xl space-y-5">
      <div>
        <h1 className="text-lg font-semibold tracking-tight text-foreground">{label}</h1>
        <p className="mt-1 text-sm text-muted">Manage how rally behaves on this device.</p>
      </div>
      {cards.map((card, index) => (
        <div key={index}>{card}</div>
      ))}
      {status && <p className="text-sm text-muted">{status}</p>}
    </div>
  );
}
