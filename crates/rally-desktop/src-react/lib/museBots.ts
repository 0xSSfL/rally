/**
 * Ship gate: Muse Bots is a mock-transport prototype. It exists only in
 * dev builds; production builds get no route and no sidebar entry until a
 * real transport is proven with a dedicated interactively signed-in
 * account (docs/muse-bots.md). AGENTS.md: no future pages, no fake features.
 */
export const MUSE_BOTS_ENABLED: boolean = import.meta.env.DEV;

/**
 * Muse Bots — clean-room prototype core.
 *
 * A "bot" is one personal Muse (muse.ai) account the user signs into
 * themselves, surfaced in Rally as an ordinary task/thread with its own
 * memory, skills and schedules, and reachable over Muse Network.
 *
 * Transport is an interface on purpose: personal Muse has no public API,
 * so the real adapter would speak Muse's internal web protocol from a
 * session the user established interactively. That adapter does not exist
 * yet — this module ships a deterministic MOCK transport, clearly labelled
 * everywhere it surfaces, so the UI, dispatch lifecycle, approval gating
 * and quota behaviour can be reviewed before any account is connected.
 *
 * Hard rules encoded here:
 * - No credential handling: sign-in is interactive in the user's browser;
 *   Rally never asks for a password or a pasted cookie. Inputs that look
 *   like session secrets are rejected, never stored or logged.
 * - No limit evasion: bots are distinct roles/accounts the user owns.
 *   When a bot hits its usage limit, work queues until reset — it is
 *   never silently rotated to another account to dodge the limit.
 * - Approvals stay with the user: a bot asking for approval surfaces in
 *   Rally and blocks its task until the user decides.
 */

export type MuseBotStatus =
  | "not-connected"
  | "connecting"
  | "ready"
  | "working"
  | "waiting-approval"
  | "limit-reached"
  | "offline";

export interface MuseBotQuota {
  /** Fraction of the current usage window consumed, 0..1, when known. */
  usedFraction: number | null;
  /** ISO timestamp the window resets, when known. */
  resetsAt: string | null;
}

export interface MuseBot {
  id: string;
  /** Display name the user gave this bot, e.g. "Researcher". */
  name: string;
  /** Role/purpose, e.g. "Research and briefs". Distinct role, not a spare account. */
  role: string;
  status: MuseBotStatus;
  /** True while this entry is sample data from the mock transport. */
  sample: boolean;
  quota: MuseBotQuota;
  /** Muse Network identity, once connected. */
  networkId: string | null;
  peerCount: number;
  memoryNotes: number;
  skillCount: number;
  scheduleCount: number;
  lastActivityAt: string | null;
}

export interface MuseNetworkPeer {
  id: string;
  name: string;
  /** Which local bot this peer is connected to. */
  viaBotId: string;
  state: "connected" | "invited" | "pending-incoming";
}

export interface MuseNetworkRoom {
  id: string;
  name: string;
  memberBotIds: string[];
  peerNames: string[];
}

export type MuseTaskState =
  | "queued"
  | "running"
  | "waiting-approval"
  | "done"
  | "failed";

export interface MuseTask {
  id: string;
  botId: string;
  prompt: string;
  state: MuseTaskState;
  /** Set when the bot is blocked on the user's decision. */
  approvalQuestion: string | null;
  result: string | null;
  createdAt: string;
}

/**
 * The boundary a real adapter must implement. Every method maps to an
 * action the signed-in user could take in muse.ai themselves; Rally
 * adds no capability the account does not already have.
 */
export interface MuseTransport {
  readonly kind: "mock" | "muse-web";
  listBots(): Promise<MuseBot[]>;
  listPeers(): Promise<MuseNetworkPeer[]>;
  listRooms(): Promise<MuseNetworkRoom[]>;
  dispatch(botId: string, prompt: string): Promise<MuseTask>;
  decideApproval(taskId: string, approved: boolean): Promise<MuseTask>;
  invitePeer(botId: string, peerName: string): Promise<MuseNetworkPeer>;
}

/** Inputs that look like pasted session secrets are refused outright. */
export function looksLikeSecret(input: string): boolean {
  const value = input.trim();
  if (/(cookie|session|token|bearer|password)\s*[:=]/i.test(value)) return true;
  if (/\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{5,}\b/.test(value)) return true; // JWT
  if (/\b(sk-[A-Za-z0-9_-]{16,}|ghp_[A-Za-z0-9]{20,}|xox[baprs]-[A-Za-z0-9-]{10,})\b/.test(value)) return true;
  if (/https?:\/\/\S*[?&](token|session|key|auth)=/i.test(value)) return true; // tokenised link
  // A long high-entropy token, standalone or embedded, is not prompt text.
  for (const token of value.split(/\s+/)) {
    if (token.length >= 40 && /[A-Za-z]/.test(token) && /[0-9]/.test(token)) return true;
  }
  return false;
}

export function validateDispatch(bot: MuseBot, prompt: string): string | null {
  if (looksLikeSecret(prompt)) {
    return "That looks like a pasted secret. Rally never accepts passwords, cookies or tokens — sign in interactively instead.";
  }
  if (!prompt.trim()) return "Write the task first.";
  if (bot.status === "not-connected") {
    return `${bot.name} is not connected yet. Add the account with interactive sign-in first.`;
  }
  if (bot.status === "offline") return `${bot.name} is offline.`;
  if (bot.status === "connecting") return `${bot.name} is still connecting.`;
  if (bot.status === "waiting-approval") return `${bot.name} is waiting for your approval first.`;
  return null;
}

/**
 * Where a dispatched task starts. A bot at its usage limit queues the
 * work until reset — deliberately no failover to another bot/account.
 */
export function initialTaskState(bot: MuseBot): MuseTaskState {
  return bot.status === "limit-reached" ? "queued" : "running";
}

const SAMPLE_BOTS: MuseBot[] = [
  {
    id: "sample-researcher",
    name: "Researcher",
    role: "Research and briefs",
    status: "ready",
    sample: true,
    quota: { usedFraction: 0.42, resetsAt: null },
    networkId: null,
    peerCount: 2,
    memoryNotes: 128,
    skillCount: 6,
    scheduleCount: 3,
    lastActivityAt: null,
  },
  {
    id: "sample-operator",
    name: "Operator",
    role: "Operations",
    status: "working",
    sample: true,
    quota: { usedFraction: 0.71, resetsAt: null },
    networkId: null,
    peerCount: 4,
    memoryNotes: 342,
    skillCount: 11,
    scheduleCount: 5,
    lastActivityAt: null,
  },
  {
    id: "sample-producer",
    name: "Producer",
    role: "Creative production",
    status: "limit-reached",
    sample: true,
    quota: { usedFraction: 1, resetsAt: null },
    networkId: null,
    peerCount: 1,
    memoryNotes: 87,
    skillCount: 4,
    scheduleCount: 2,
    lastActivityAt: null,
  },
];

/**
 * Deterministic in-memory transport for UI review. It never touches the
 * network, never sees a credential, and every bot it returns is flagged
 * `sample: true` so the UI can label it.
 */
export class MockMuseTransport implements MuseTransport {
  readonly kind = "mock" as const;
  private bots = SAMPLE_BOTS.map((bot) => ({ ...bot, quota: { ...bot.quota } }));
  private tasks = new Map<string, MuseTask>();
  private peers: MuseNetworkPeer[] = [
    { id: "peer-1", name: "Peer Muse", viaBotId: "sample-researcher", state: "connected" },
    { id: "peer-2", name: "Producer", viaBotId: "sample-operator", state: "connected" },
  ];
  private counter = 0;

  async listBots(): Promise<MuseBot[]> {
    return this.bots.map((bot) => ({ ...bot, quota: { ...bot.quota } }));
  }

  async listPeers(): Promise<MuseNetworkPeer[]> {
    return this.peers.map((peer) => ({ ...peer }));
  }

  async listRooms(): Promise<MuseNetworkRoom[]> {
    return [
      {
        id: "room-studio",
        name: "Studio",
        memberBotIds: ["sample-researcher", "sample-operator", "sample-producer"],
        peerNames: ["Peer Muse"],
      },
    ];
  }

  async dispatch(botId: string, prompt: string): Promise<MuseTask> {
    const bot = this.bots.find((entry) => entry.id === botId);
    if (!bot) throw new Error(`Unknown bot: ${botId}`);
    const problem = validateDispatch(bot, prompt);
    if (problem) throw new Error(problem);
    this.counter += 1;
    // Mock-only keyword scan. Real approvals must arrive as transport
    // events from the bot, never inferred from prompt wording.
    const needsApproval = /\b(publish|publishing|upload|post|spend|buy|delete|send)\b/i.test(prompt);
    const task: MuseTask = {
      id: `mock-task-${this.counter}`,
      botId,
      prompt: prompt.trim(),
      // Approval first, even at the usage limit: approve -> queued.
      state: needsApproval
        ? "waiting-approval"
        : initialTaskState(bot) === "queued"
          ? "queued"
          : "done",
      approvalQuestion: needsApproval
        ? `${bot.name} wants your approval before continuing: "${prompt.trim()}"`
        : null,
      result: needsApproval
        ? null
        : initialTaskState(bot) === "queued"
          ? "Queued until this bot's usage window resets. Not rotated to another account."
          : "Mock result — no real Muse was contacted.",
      createdAt: new Date().toISOString(),
    };
    this.tasks.set(task.id, task);
    return { ...task };
  }

  async decideApproval(taskId: string, approved: boolean): Promise<MuseTask> {
    const task = this.tasks.get(taskId);
    if (!task) throw new Error(`Unknown task: ${taskId}`);
    if (task.state !== "waiting-approval") return { ...task };
    const bot = this.bots.find((entry) => entry.id === task.botId);
    task.approvalQuestion = null;
    if (!approved) {
      task.state = "failed";
      task.result = "Declined in Rally. The bot was told no.";
    } else if (bot && initialTaskState(bot) === "queued") {
      task.state = "queued";
      task.result =
        "Approved. Queued until this bot's usage window resets. Not rotated to another account.";
    } else {
      task.state = "done";
      task.result = "Approved in Rally. Mock result — no real Muse was contacted.";
    }
    return { ...task };
  }

  async invitePeer(botId: string, peerName: string): Promise<MuseNetworkPeer> {
    if (!this.bots.some((entry) => entry.id === botId)) {
      throw new Error(`Unknown bot: ${botId}`);
    }
    if (this.peers.some((peer) => peer.viaBotId === botId && peer.name.toLowerCase() === peerName.trim().toLowerCase())) {
      throw new Error(`${peerName.trim()} is already invited via this bot.`);
    }
    if (looksLikeSecret(peerName)) {
      throw new Error("Invite by name or invite link only — never paste a session secret.");
    }
    if (!peerName.trim()) throw new Error("Name the Muse you want to invite.");
    this.counter += 1;
    const peer: MuseNetworkPeer = {
      id: `peer-invite-${this.counter}`,
      name: peerName.trim(),
      viaBotId: botId,
      state: "invited",
    };
    this.peers.push(peer);
    return { ...peer };
  }
}
