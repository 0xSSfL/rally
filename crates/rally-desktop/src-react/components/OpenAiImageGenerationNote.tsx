import { Icon } from "./icons";
import {
  OPENAI_IMAGE_GENERATION_LINES,
  OPENAI_IMAGE_GENERATION_TITLE,
} from "../lib/imageGeneration";

/**
 * Honest per-method capability note shown wherever the OpenAI provider or
 * its models appear: the GUI cannot see which sign-in backs the
 * connection, so it says which methods can generate images and how to
 * switch instead of implying the current one can.
 */
export function OpenAiImageGenerationNote({ className = "" }: { className?: string }) {
  return (
    <div
      className={`rounded-lg border border-border/60 bg-canvas/60 px-3 py-2 ${className}`}
    >
      <p className="flex items-center gap-1.5 text-sm font-medium text-foreground">
        <Icon name="image" className="size-4 shrink-0 text-muted" />
        {OPENAI_IMAGE_GENERATION_TITLE}
      </p>
      {OPENAI_IMAGE_GENERATION_LINES.map((line) => (
        <p key={line} className="mt-1 text-sm text-muted">
          {line}
        </p>
      ))}
    </div>
  );
}
