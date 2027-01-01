/**
 * Settings → Memory (Obsidian) — the learning loop, wired.
 *
 * The Memory Vault vault stays on this PC (control) and is never copied
 * to an environment. The server is the authority: vault path, retrieval /
 * reviewed write-back / lesson-capture opt-ins (all default off) and
 * per-environment grants live in the control server's `memory.json` and
 * are enforced there — this page only edits that config and reviews the
 * write-back queue. Agent proposals land in the vault only after the
 * owner approves them here; overlapping proposals need an explicit
 * forced approval, and a note changed since the proposal conflicts
 * instead of being silently merged.
 */
import { useCallback, useEffect, useRef, useState } from "react";

import {
  errorMessage,
  listEnvironments,
  memoryVaultStatus,
  pickFolder,
  type EnvironmentInfo,
  type MemoryVaultStatus,
} from "../../lib/api";
import { setEnvironmentMemoryAccess } from "../../lib/environments";
import {
  memoryTestErrorFeedback,
  memoryTestFeedback,
  type MemoryTestFeedback,
} from "../../lib/memoryTest";
import {
  decideMemoryProposal,
  fetchMemoryConfig,
  fetchMemoryQueue,
  memoryLessonCaptureEnabled,
  memoryRetrievalEnabled,
  memoryVaultPath,
  memoryWritebackEnabled,
  saveMemoryConfig,
  type MemoryConfig,
  type MemoryProposal,
  type MemoryQueue,
} from "../../lib/memory";
import { Icon } from "../icons";
import { Badge, Button, Card, Row, TextInput, Toggle } from "../ui";

export function MemorySettings() {
  const [config, setConfig] = useState<MemoryConfig | null>(null);
  const [path, setPath] = useState(() => memoryVaultPath());
  const [status, setStatus] = useState<MemoryVaultStatus | null>(null);
  const [checking, setChecking] = useState(false);
  const [testFeedback, setTestFeedback] = useState<MemoryTestFeedback | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [environments, setEnvironments] = useState<EnvironmentInfo[]>([]);
  const [queue, setQueue] = useState<MemoryQueue>({ proposals: [], recentlySaved: [] });
  const [deciding, setDeciding] = useState("");
  const busyRef = useRef(false);

  const check = useCallback(async (value: string, explicit = false) => {
    if (!value.trim()) {
      setStatus(null);
      if (explicit) {
        setTestFeedback(memoryTestErrorFeedback("enter the vault folder path first."));
      }
      return false;
    }
    setChecking(true);
    if (explicit) {
      // A fast retest can return the identical badge; this line (and the
      // timestamped result below) is what proves the click did something.
      setTestFeedback({ kind: "testing", message: "Testing connection…" });
    }
    try {
      const result = await memoryVaultStatus(value);
      setStatus(result);
      if (explicit) setTestFeedback(memoryTestFeedback(result));
      return true;
    } catch (cause) {
      setStatus(null);
      const message = errorMessage(cause);
      if (explicit) setTestFeedback(memoryTestErrorFeedback(message));
      else setError(message);
      return false;
    } finally {
      setChecking(false);
    }
  }, []);

  const refreshQueue = useCallback(async () => {
    try {
      setQueue(await fetchMemoryQueue());
    } catch {
      // Older server without the queue: honest empty state below.
      setQueue({ proposals: [], recentlySaved: [] });
    }
  }, []);

  useEffect(() => {
    fetchMemoryConfig()
      .then((loaded) => {
        setConfig(loaded);
        setPath(loaded.vaultPath || memoryVaultPath());
        void check(loaded.vaultPath || memoryVaultPath());
      })
      .catch(() => {
        // Older server: fall back to the local mirror, labelled as such.
        setConfig({
          vaultPath: memoryVaultPath(),
          retrievalEnabled: memoryRetrievalEnabled(),
          writebackEnabled: memoryWritebackEnabled(),
          lessonCaptureEnabled: memoryLessonCaptureEnabled(),
          environmentAccess: {},
          decayHalfLifeDays: 180,
          proposalTtlDays: 30,
        });
        setNotice("This server has no memory config endpoint yet — showing local preferences only; nothing is enforced server-side.");
        void check(memoryVaultPath());
      });
    listEnvironments()
      .then((rows) => setEnvironments(rows.filter((row) => row.kind !== "local")))
      .catch(() => setEnvironments([]));
    void refreshQueue();
  }, [check, refreshQueue]);

  async function update(
    patch: Partial<MemoryConfig>,
    message?: string,
  ): Promise<string | null> {
    if (!config) return "memory settings are still loading";
    const next = { ...config, ...patch };
    setConfig(next);
    try {
      const saved = await saveMemoryConfig(next);
      setConfig(saved);
      setPath(saved.vaultPath);
      if (message) setNotice(message);
      return null;
    } catch (cause) {
      const failure = errorMessage(cause);
      setError(`Could not save memory settings: ${failure}`);
      // Re-sync with the server's truth rather than showing a phantom toggle.
      fetchMemoryConfig().then(setConfig).catch(() => undefined);
      return failure;
    }
  }

  // One guarded save-then-test path for Test, Browse, and blur: busy spans
  // the whole operation, so no overlapping runs and no blur race.
  async function saveAndTest(value: string, explicit: boolean) {
    if (busyRef.current) return;
    busyRef.current = true;
    setChecking(true);
    setError("");
    if (explicit) {
      setTestFeedback({ kind: "testing", message: "Testing connection…" });
    }
    try {
      const saveFailure = await update({ vaultPath: value });
      const tested = await check(value, explicit);
      if (saveFailure) {
        // Preserve the cause: check() no longer clears it, and this line
        // stands whether the read-only test passed or failed.
        setError(
          tested
            ? `The test ran, but saving the vault path failed: ${saveFailure}`
            : `Saving the vault path also failed: ${saveFailure}`,
        );
      }
    } finally {
      busyRef.current = false;
      setChecking(false);
    }
  }

  async function browse() {
    const picked = await pickFolder("Choose the Memory Vault vault folder");
    if (picked) {
      setPath(picked);
      await saveAndTest(picked, true);
    } else {
      setNotice("No folder chosen — type the absolute vault path instead.");
    }
  }

  async function decide(proposal: MemoryProposal, decision: "approve" | "reject") {
    setDeciding(proposal.id);
    setError("");
    try {
      const force =
        decision === "approve" &&
        proposal.conflictWith.length > 0 &&
        window.confirm(
          `“${proposal.title}” overlaps another pending proposal. Approve it anyway? The other stays queued for your decision.`,
        );
      if (decision === "approve" && proposal.conflictWith.length > 0 && !force) return;
      const decided = await decideMemoryProposal(proposal.id, decision, force);
      setNotice(
        decision === "approve"
          ? `Saved to the vault: ${decided.savedPath ?? proposal.targetPath}`
          : `Rejected “${proposal.title}” — nothing was written.`,
      );
      await refreshQueue();
    } catch (cause) {
      setError(errorMessage(cause));
      await refreshQueue();
    } finally {
      setDeciding("");
    }
  }

  const retrieval = config?.retrievalEnabled ?? false;
  const writeback = config?.writebackEnabled ?? false;
  const lessonCapture = config?.lessonCaptureEnabled ?? false;

  return (
    <div className="flex flex-col gap-6">
      <Card
        title="Obsidian memory — Memory Vault"
        description="Rally's second long memory. The vault stays on this PC (control) and is never copied wholesale to a server."
      >
        <label className="block">
          <span className="mb-1.5 block text-sm font-medium text-foreground">
            Vault folder on this PC
          </span>
          <span className="flex gap-2">
            <TextInput
              value={path}
              onChange={(event) => {
                setPath(event.target.value);
                setStatus(null);
                setTestFeedback(null);
                setError("");
              }}
              disabled={checking}
              onBlur={(event) => {
                // Clicking Test/Browse handles save+test itself; blur must
                // not launch a second racing save/check of the old path.
                const next = event.relatedTarget as HTMLElement | null;
                if (next?.closest("[data-memory-action]")) return;
                if (path.trim() && path.trim() !== config?.vaultPath) {
                  void saveAndTest(path.trim(), false);
                }
              }}
              placeholder="/home/you/Notes/Memory Vault"
              autoComplete="off"
              spellCheck={false}
              className="min-w-0 flex-1"
            />
            <Button variant="secondary" data-memory-action disabled={checking} onClick={() => void browse()}>
              <Icon name="folder" className="size-4 text-muted" />
              Browse…
            </Button>
            <Button
              variant="primary"
              disabled={checking || !path.trim()}
              aria-busy={checking}
              data-memory-action
              onClick={() => void saveAndTest(path.trim(), true)}
            >
              {checking && <Icon name="loader" className="size-4 animate-spin" />}
              {checking ? "Testing…" : "Test connection"}
            </Button>
          </span>
          <span className="mt-1.5 block text-xs leading-relaxed text-muted">
            Saved in the control server's memory config and enforced there. The test is
            read-only: the folder exists, it is an Obsidian vault (<code>.obsidian/</code>),
            and how many notes it holds.
          </span>
        </label>

        {testFeedback && (
          <p
            role={testFeedback.kind === "error" ? "alert" : "status"}
            className={`mt-3 flex items-center gap-2 text-sm ${
              testFeedback.kind === "error"
                ? "text-danger"
                : testFeedback.kind === "success"
                  ? "text-foreground"
                  : "text-muted"
            }`}
          >
            <Icon
              name={
                testFeedback.kind === "testing"
                  ? "loader"
                  : testFeedback.kind === "success"
                    ? "check"
                    : "alertTriangle"
              }
              className={`size-4 shrink-0 ${testFeedback.kind === "testing" ? "animate-spin" : ""}`}
            />
            <span>{testFeedback.message}</span>
          </p>
        )}
        {status && (
          <p role="status" className="mt-3 flex flex-wrap items-center gap-2 text-sm text-muted">
            <Badge tone={status.isVault ? "accent" : "muted"}>
              {status.isVault
                ? `Connected · ${status.noteCount}${status.truncated ? "+" : ""} notes`
                : status.exists
                  ? "Folder found — not a vault yet"
                  : "Not found"}
            </Badge>
            <span>{status.message}</span>
          </p>
        )}
        {error && (
          <p role="alert" className="mt-3 text-sm text-danger">
            {error}
          </p>
        )}
        {notice && <p className="mt-3 text-sm text-muted">{notice}</p>}
      </Card>

      <Card
        title="How agents use memory"
        description="Enforced by the control server. Retrieval is ranked and excerpt-capped; write-back is reviewed by you; lesson capture feeds the same queue at session end. Turn any of it off here to opt out."
      >
        <Row
          label="Memory retrieval"
          hint="Agents may search relevant notes (read-only, ranked with recency decay; superseded notes excluded). Answers are excerpts — the vault itself never leaves this PC."
        >
          <Toggle
            label="Memory retrieval"
            checked={retrieval}
            onChange={(value) => void update({ retrievalEnabled: value })}
          />
        </Row>
        <Row
          label="Reviewed write-back"
          hint="When on, agents may propose notes/changes; nothing lands in the vault until you approve it in the queue below."
        >
          <Toggle
            label="Reviewed write-back"
            checked={writeback}
            onChange={(value) =>
              void update(
                { writebackEnabled: value },
                value
                  ? "Reviewed write-back on: agent proposals will wait for your approval below."
                  : "Reviewed write-back off: agents cannot propose vault changes.",
              )
            }
          />
        </Row>
        <Row
          label="Lesson capture at session end"
          hint="When on (with write-back), a finished session may propose durable lessons into the review queue — deduped, secret-screened, expiring if unreviewed."
        >
          <Toggle
            label="Lesson capture at session end"
            checked={lessonCapture}
            onChange={(value) => void update({ lessonCaptureEnabled: value })}
          />
        </Row>
      </Card>

      <Card
        title="Per-environment memory access"
        description="Enforced server-side: an environment's sessions reach memory only through this PC's proxy, with reviewed write-back — never a vault copy. Off by default."
      >
        {environments.length === 0 ? (
          <p className="py-4 text-center text-sm text-muted">
            No environments saved yet. Add one in Settings → Environments, then choose
            whether its sessions may use memory.
          </p>
        ) : (
          environments.map((environment) => (
            <Row
              key={environment.id}
              label={environment.name}
              hint={`Workspace on ${environment.name} · memory via control proxy`}
            >
              <Toggle
                label={`Obsidian memory access for ${environment.name}`}
                checked={config?.environmentAccess[environment.id] === true}
                onChange={(value) => {
                  // Mirror for Settings → Environments; server grant is authoritative.
                  setEnvironmentMemoryAccess(environment.id, value);
                  const environmentAccess = { ...(config?.environmentAccess ?? {}) };
                  if (value) environmentAccess[environment.id] = true;
                  else delete environmentAccess[environment.id];
                  void update({ environmentAccess });
                }}
              />
            </Row>
          ))
        )}
      </Card>

      <Card
        title="Write-back approval queue"
        description="Agent proposals waiting for your review before they land in the vault. Pending proposals expire if unreviewed."
      >
        {queue.proposals.length === 0 ? (
          <p className="py-4 text-center text-sm text-muted">
            No proposals waiting.
            {writeback
              ? " When an agent proposes a note or a session captures a lesson, it will appear here for approval instead of writing directly."
              : " Enable reviewed write-back above to let agents propose changes."}
          </p>
        ) : (
          queue.proposals.map((proposal) => (
            <div key={proposal.id} className="border-b border-border py-3 last:border-b-0">
              <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-foreground">
                {proposal.title}
                <Badge tone="muted">{proposal.kind}</Badge>
                {proposal.conflictWith.length > 0 && (
                  <Badge tone="accent">overlaps another proposal</Badge>
                )}
              </p>
              <p className="mt-1 text-xs text-muted">
                → {proposal.targetPath}
                {proposal.environmentId ? ` · from ${proposal.environmentId}` : " · local"}
                {proposal.sessionId ? ` · session ${proposal.sessionId}` : ""}
              </p>
              <p className="mt-2 whitespace-pre-wrap text-sm leading-relaxed text-muted">
                {proposal.body}
              </p>
              {proposal.evidence.length > 0 && (
                <p className="mt-1 text-xs text-muted">
                  Evidence: {proposal.evidence.join(" · ")}
                </p>
              )}
              <div className="mt-2 flex gap-2">
                <Button
                  size="xs"
                  variant="primary"
                  disabled={deciding === proposal.id}
                  onClick={() => void decide(proposal, "approve")}
                >
                  Approve &amp; save
                </Button>
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={deciding === proposal.id}
                  onClick={() => void decide(proposal, "reject")}
                >
                  Reject
                </Button>
              </div>
            </div>
          ))
        )}
      </Card>

      <Card
        title="Recently saved by agents"
        description="Approved proposals that landed in the vault, newest first."
      >
        {queue.recentlySaved.length === 0 ? (
          <p className="py-4 text-center text-sm text-muted">
            Nothing saved by agents yet. Approved proposals will be listed here with
            their vault path.
          </p>
        ) : (
          queue.recentlySaved.map((proposal) => (
            <Row
              key={proposal.id}
              label={proposal.title}
              hint={proposal.savedPath ?? proposal.targetPath}
            >
              <Badge tone="accent">saved</Badge>
            </Row>
          ))
        )}
      </Card>
    </div>
  );
}
