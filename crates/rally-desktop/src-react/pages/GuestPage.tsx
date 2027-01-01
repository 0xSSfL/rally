import { Link } from "@tanstack/react-router";

import { Icon } from "../components/icons";
import { Card } from "../components/ui";

/**
 * Guest entry (route `/guest`).
 *
 * Rally has no guest account or guest role that this page can grant,
 * check, or enforce — access is decided by the server you connect to and
 * the credentials (address, token, pairing code) you connect with. The
 * old page hid that behind "guest access" wording and two equal-weight
 * buttons. This version says it plainly, separates what connecting does
 * and doesn't do, and makes the two real choices unequal: connecting to
 * a server someone shared is the reason you're here; opening your own
 * rally is the fallback.
 */

const PRIMARY_LINK =
  "flex min-h-12 w-full items-center justify-center gap-2 rounded-lg bg-accent px-4 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent";
const SECONDARY_LINK =
  "flex min-h-11 w-full items-center justify-center gap-2 rounded-lg border border-border px-4 text-sm text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent [@media(pointer:coarse)]:min-h-12";

export default function GuestPage() {
  return (
    <main className="flex min-h-0 flex-1 items-start justify-center overflow-y-auto bg-canvas p-6 sm:items-center">
      <div className="w-full max-w-md">
        <div className="text-center">
          <span className="mx-auto grid size-12 place-items-center rounded-xl bg-accent/15 text-accent">
            <Icon name="users" className="size-5" />
          </span>
          <h1 className="mt-4 text-lg font-semibold tracking-tight text-foreground">
            Joining someone else’s rally?
          </h1>
          <p className="mt-2 text-sm leading-relaxed text-muted">
            If someone shared their rally server with you, connect this client to it.
            There’s no guest account to create — the server and the credentials they gave
            you decide what you can see and change.
          </p>
        </div>

        <Card className="mt-6" title="Before you connect">
          <ul className="space-y-3 text-sm leading-relaxed">
            <li className="flex gap-2.5">
              <Icon name="check" className="mt-0.5 size-4 shrink-0 text-success" />
              <span className="text-muted">
                <span className="font-medium text-foreground">You can</span> use the
                projects and threads that server exposes to your connection, exactly as
                its owner set it up.
              </span>
            </li>
            <li className="flex gap-2.5">
              <Icon name="x" className="mt-0.5 size-4 shrink-0 text-danger" />
              <span className="text-muted">
                <span className="font-medium text-foreground">This page can’t</span>{" "}
                verify or limit your permissions, and rally has no read-only guest mode
                it can switch on for you.
              </span>
            </li>
            <li className="flex gap-2.5">
              <Icon name="key" className="mt-0.5 size-4 shrink-0 text-warning" />
              <span className="text-muted">
                <span className="font-medium text-foreground">Treat the address,
                token, or pairing code like a key.</span>{" "}
                Only connect to a server you trust, and don’t pass the credentials on —
                whoever holds them may get the same access you do.
              </span>
            </li>
          </ul>
        </Card>

        <div className="mt-6 space-y-2">
          <Link to="/connect" className={PRIMARY_LINK}>
            <Icon name="link" className="size-4" />
            Connect to a shared server
          </Link>
          <Link to="/" className={SECONDARY_LINK}>
            Open my own rally instead
          </Link>
        </div>
        <p className="mt-4 text-center text-11 text-muted">
          No one shared a server with you? Your own rally is the right door — nothing on
          this page grants access to anyone else’s.
        </p>
      </div>
    </main>
  );
}
