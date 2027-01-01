import { useEffect, useMemo, useState } from "react";

import { Icon } from "../components/icons";
import { Badge, Button, Card, Page, TextInput } from "../components/ui";
import {
  MockMuseTransport,
  type MuseBot,
  type MuseNetworkPeer,
  type MuseNetworkRoom,
  type MuseTask,
} from "../lib/museBots";

/**
 * Muse Bots prototype. The transport is a mock until a real account is
 * connected interactively — the banner says so, sample bots are labelled,
 * and nothing here pretends a real Muse was contacted.
 */
const transport = new MockMuseTransport();

const STATUS_LABEL: Record<MuseBot["status"], string> = {
  "not-connected": "Not connected",
  connecting: "Connecting…",
  ready: "Ready",
  working: "Working",
  "waiting-approval": "Waiting for you",
  "limit-reached": "Limit reached — queued",
  offline: "Offline",
};

export default function MuseBotsPage() {
  const [bots, setBots] = useState<MuseBot[]>([]);
  const [peers, setPeers] = useState<MuseNetworkPeer[]>([]);
  const [rooms, setRooms] = useState<MuseNetworkRoom[]>([]);
  const [tasks, setTasks] = useState<MuseTask[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [prompt, setPrompt] = useState("");
  const [invite, setInvite] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [showAdd, setShowAdd] = useState(false);

  useEffect(() => {
    void (async () => {
      const [nextBots, nextPeers, nextRooms] = await Promise.all([
        transport.listBots(),
        transport.listPeers(),
        transport.listRooms(),
      ]);
      setBots(nextBots);
      setPeers(nextPeers);
      setRooms(nextRooms);
      setSelectedId(nextBots[0]?.id ?? null);
    })();
  }, []);

  const selected = useMemo(
    () => bots.find((bot) => bot.id === selectedId) ?? null,
    [bots, selectedId],
  );
  const approvals = tasks.filter((task) => task.state === "waiting-approval");

  const dispatch = async () => {
    if (!selected) return;
    setError(null);
    try {
      const task = await transport.dispatch(selected.id, prompt);
      setTasks((current) => [task, ...current]);
      setPrompt("");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const decide = async (task: MuseTask, approved: boolean) => {
    const decided = await transport.decideApproval(task.id, approved);
    setTasks((current) =>
      current.map((entry) => (entry.id === decided.id ? decided : entry)),
    );
  };

  const invitePeer = async () => {
    if (!selected) return;
    setError(null);
    try {
      const peer = await transport.invitePeer(selected.id, invite);
      setPeers((current) => [...current, peer]);
      setInvite("");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  return (
    <Page
      eyebrow="Muse Network"
      title="Bots"
      description="Your Muse bots in Rally — each one an ordinary task thread with its own memory, skills and schedules."
      actions={
        <Button variant="primary" aria-expanded={showAdd} onClick={() => setShowAdd((value) => !value)}>
          <Icon name="plus" className="size-4" /> Add a Muse
        </Button>
      }
    >
      <div className="mx-auto flex max-w-5xl flex-col gap-4">
        {transport.kind === "mock" && (
        <p
          role="note"
          className="rounded-xl border border-accent/40 bg-accent/10 px-4 py-3 text-sm text-foreground"
        >
          <strong>Prototype — mock transport.</strong> No Muse account is
          connected and nothing leaves this device. Sample bots show the
          shape; connecting a real Muse needs your interactive sign-in.
        </p>
        )}

        {showAdd && (
          <Card title="Add a Muse" description="You sign in yourself — Rally never sees your password.">
            <div className="flex flex-col gap-2 px-4 py-3 text-sm text-muted">
              <p>1. Rally opens muse.ai in an isolated sign-in window.</p>
              <p>2. You sign in there, with your own account and 2FA.</p>
              <p>
                3. The session stays in your OS keychain (0600 fallback), never
                in chat, logs or the repo. Use a dedicated account per bot.
              </p>
              <p className="text-foreground">
                Real sign-in is not wired yet — this is the flow under review.
              </p>
            </div>
          </Card>
        )}

        {error && (
          <p role="alert" className="rounded-xl border border-danger/40 bg-danger/10 px-4 py-3 text-sm text-danger">
            {error}
          </p>
        )}

        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {bots.map((bot) => (
            <button
              key={bot.id}
              type="button"
              onClick={() => setSelectedId(bot.id)}
              aria-pressed={bot.id === selectedId}
              className={`flex flex-col gap-2 rounded-xl border p-4 text-start outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                bot.id === selectedId
                  ? "border-accent/60 bg-accent/10"
                  : "border-border bg-surface hover:bg-canvas"
              }`}
            >
              <span className="flex items-center gap-2">
                <span className="grid size-9 place-items-center rounded-lg bg-accent/15 text-accent">
                  <Icon name="bot" className="size-4" />
                </span>
                <span className="min-w-0 flex-1">
                  <span dir="auto" className="block truncate text-sm font-medium text-foreground">{bot.name}</span>
                  <span className="block truncate text-11 text-muted">{bot.role}</span>
                </span>
                {bot.sample && <Badge tone="muted">Sample</Badge>}
              </span>
              <span className="flex flex-wrap gap-1.5">
                <Badge tone={bot.status === "limit-reached" ? "muted" : "accent"}>
                  {STATUS_LABEL[bot.status]}
                </Badge>
                <Badge>{bot.peerCount} network peers</Badge>
                <Badge>{bot.memoryNotes} memories</Badge>
                <Badge>{bot.skillCount} skills</Badge>
                <Badge>{bot.scheduleCount} schedules</Badge>
              </span>
              {bot.quota.usedFraction !== null && (
                <span className="block">
                  <span className="mb-1 flex justify-between text-11 text-muted">
                    <span>Usage window</span>
                    <span>{Math.round(bot.quota.usedFraction * 100)}%</span>
                  </span>
                  <span role="progressbar" aria-valuenow={Math.round(Math.min(1, Math.max(0, bot.quota.usedFraction)) * 100)} aria-valuemin={0} aria-valuemax={100} className="block h-1.5 overflow-hidden rounded-full bg-canvas">
                    <span
                      className="block h-full rounded-full bg-accent"
                      style={{ width: `${Math.round(Math.min(1, Math.max(0, bot.quota.usedFraction)) * 100)}%` }}
                    />
                  </span>
                </span>
              )}
            </button>
          ))}
        </div>

        {approvals.length > 0 && (
          <Card title="Waiting for your approval" description="Bots stop here until you decide.">
            <div className="flex flex-col divide-y divide-border/50">
              {approvals.map((task) => (
                <div key={task.id} className="flex flex-wrap items-center gap-3 px-4 py-3">
                  <Icon name="shield" className="size-4 shrink-0 text-accent" />
                  <p dir="auto" className="min-w-0 flex-1 text-sm text-foreground">{task.approvalQuestion}</p>
                  <Button variant="primary" aria-label={`Approve: ${task.prompt}`} onClick={() => void decide(task, true)}>Approve</Button>
                  <Button aria-label={`Decline: ${task.prompt}`} onClick={() => void decide(task, false)}>Decline</Button>
                </div>
              ))}
            </div>
          </Card>
        )}

        <div className="grid gap-4 lg:grid-cols-2">
          <Card
            title={selected ? `Dispatch to ${selected.name}` : "Dispatch"}
            description="The task becomes an ordinary Rally thread for this bot."
          >
            <div className="flex flex-col gap-3 px-4 py-3">
              <div className="flex gap-2">
                <TextInput
                  value={prompt}
                  onChange={(event) => setPrompt(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") void dispatch();
                  }}
                  placeholder="e.g. Find the best moment in the last stream"
                  aria-label="Task for the selected bot"
                  className="min-w-0 flex-1"
                />
                <Button variant="primary" onClick={() => void dispatch()}>
                  <Icon name="send" className="size-4" /> Send
                </Button>
              </div>
              {tasks.length === 0 ? (
                <p className="text-sm text-muted">No tasks dispatched yet in this prototype session.</p>
              ) : (
                <ul className="flex flex-col gap-2">
                  {tasks.map((task) => (
                    <li key={task.id} className="rounded-lg border border-border bg-canvas px-3 py-2 text-sm">
                      <span className="flex items-center gap-2">
                        <Badge tone={task.state === "done" ? "accent" : "muted"}>{task.state}</Badge>
                        <span dir="auto" title={task.prompt} className="min-w-0 flex-1 truncate text-foreground">{task.prompt}</span>
                      </span>
                      {task.result && <p className="mt-1 text-muted">{task.result}</p>}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </Card>

          <Card title="Muse Network" description="Peers and rooms your bots can talk to. Sample data in this prototype.">
            <div className="flex flex-col gap-3 px-4 py-3">
              <ul className="flex flex-col gap-2">
                {peers.map((peer) => (
                  <li key={peer.id} className="flex items-center gap-2 text-sm">
                    <Icon name="globe" className="size-4 text-accent" />
                    <span dir="auto" className="min-w-0 flex-1 truncate text-foreground">{peer.name}</span>
                    <Badge tone={peer.state === "connected" ? "accent" : "muted"}>{peer.state}</Badge>
                  </li>
                ))}
              </ul>
              {rooms.map((room) => (
                <p key={room.id} className="rounded-lg border border-border bg-canvas px-3 py-2 text-sm text-muted">
                  <span className="font-medium text-foreground">{room.name}</span> —{" "}
                  {room.memberBotIds.length} of your bots
                  {room.peerNames.length > 0 && ` + ${room.peerNames.join(", ")}`}
                </p>
              ))}
              <div className="flex gap-2">
                <TextInput
                  value={invite}
                  onChange={(event) => setInvite(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") void invitePeer();
                  }}
                  placeholder="Invite a Muse by name"
                  aria-label="Invite a Muse by name"
                  className="min-w-0 flex-1"
                />
                <Button onClick={() => void invitePeer()}>Invite</Button>
              </div>
            </div>
          </Card>
        </div>
      </div>
    </Page>
  );
}
