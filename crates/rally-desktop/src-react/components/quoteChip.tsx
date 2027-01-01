/**
 * Selection quote card shown above the composer draft: readable snippet,
 * "Selection" (numbered when several are attached) footer, removable.
 * The quoted text itself is carried by the context chip and folded into
 * the prompt at send time — it never enters the editable draft.
 */
import { Icon } from "./icons";

export function QuoteChipCard({
  snippet,
  title,
  onRemove,
}: {
  snippet: string;
  title: string;
  onRemove: () => void;
}) {
  return (
    <li className="group relative flex w-44 max-w-full flex-col overflow-hidden rounded-xl border border-border bg-canvas text-xs text-foreground">
      <span
        dir="auto"
        title={snippet}
        className="h-[5.875rem] overflow-hidden whitespace-pre-wrap px-2.5 pe-7 pb-1.5 pt-2 leading-5 text-muted [overflow-wrap:anywhere] [display:-webkit-box] [-webkit-box-orient:vertical] [-webkit-line-clamp:4]"
      >
        {snippet.replace(/\n{2,}/g, "\n")}
      </span>
      <span className="flex items-center gap-1.5 border-t border-border/60 px-2.5 py-1.5 font-medium">
        <Icon name="chat" className="size-3.5 shrink-0 text-muted" />
        {title}
      </span>
      <button
        type="button"
        onClick={onRemove}
        aria-label={`Remove ${title}`}
        title={`Remove ${title}`}
        className="absolute end-1 top-1 grid size-5 shrink-0 place-items-center rounded-full bg-raised text-muted opacity-0 outline-none transition-opacity hover:text-foreground focus-visible:opacity-100 focus-visible:ring-1 focus-visible:ring-primary group-hover:opacity-100 [@media(hover:none)]:opacity-100"
      >
        <Icon name="x" className="size-3.5" />
      </button>
    </li>
  );
}
