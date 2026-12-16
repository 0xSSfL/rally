/**
 * Compact strip of prompts queued on the server behind the running turn.
 *
 * Each row shows the prompt text when the inbox carries it (truncated to one
 * line) or a short id for control items, plus a button to cancel it. The strip
 * renders nothing when the queue is empty.
 */
import { Icon } from "./icons";

export interface QueuedPrompt {
  id: string;
  text?: string;
}

export function PromptQueue({
  items = [],
  onCancel,
}: {
  items?: QueuedPrompt[];
  onCancel?: (id: string) => void;
}) {
  if (items.length === 0) return null;
  return (
    <div className="flex w-full flex-col gap-1 rounded-xl border border-border bg-surface/60 p-1.5">
      <div className="flex items-center gap-1.5 px-1 text-3xs font-medium uppercase tracking-wide text-muted">
        <Icon name="clock" className="size-3" />
        Queued
        <span className="text-muted">{items.length}</span>
      </div>
      <ul className="flex max-h-24 flex-col gap-0.5 overflow-y-auto">
        {items.map((item) => (
          <li
            key={item.id}
            className="group flex items-center gap-2 rounded-md px-1.5 py-1 hover:bg-raised"
          >
            <span
              className="min-w-0 flex-1 truncate text-2xs text-foreground"
              title={item.text ?? item.id}
            >
              {item.text ?? item.id.slice(0, 8)}
            </span>
            {onCancel && (
              <button
                type="button"
                aria-label={`Cancel queued prompt ${item.text ?? item.id}`}
                title="Cancel queued prompt"
                onClick={() => onCancel(item.id)}
                className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
              >
                <Icon name="x" className="size-3" />
              </button>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}
