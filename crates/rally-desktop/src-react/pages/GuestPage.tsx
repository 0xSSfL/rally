import { Link } from "@tanstack/react-router";

import { Icon } from "../components/icons";
import { Card } from "../components/ui";

export default function GuestPage() {
  return (
    <main className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto bg-canvas p-6">
      <div className="w-full max-w-md text-center">
        <span className="mx-auto grid size-12 place-items-center rounded-xl bg-accent/15 text-accent">
          <Icon name="users" className="size-5" />
        </span>
        <h1 className="mt-4 text-lg font-semibold tracking-tight text-foreground">Guest access</h1>
        <p className="mt-2 text-sm text-muted">
          You are viewing rally as a guest. Ask the owner to share a thread with you, or connect your own server.
        </p>
        <Card className="mt-6 text-left">
          <p className="text-sm leading-relaxed text-muted">
            Guest sessions are read-only unless the owner grants write access. Changes you make locally stay on this device.
          </p>
        </Card>
        <div className="mt-6 flex justify-center gap-2">
          <Link to="/connect" className="inline-flex h-8 items-center rounded-lg border border-border px-3 text-sm text-foreground">Connect</Link>
          <Link to="/" className="inline-flex h-8 items-center rounded-lg bg-accent px-3 text-sm font-medium text-onaccent">Open rally</Link>
        </div>
      </div>
    </main>
  );
}
