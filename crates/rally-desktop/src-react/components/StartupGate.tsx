/**
 * First-launch gate: the rally banner plus an environment picker. It mirrors
 * the startup flow of the TUI before dropping the user into the workspace.
 */
import { useEffect, useState } from "react";

import { listEnvironments, type EnvironmentInfo } from "../lib/api";
import {
  ENVIRONMENT_KEY,
  environmentStatusLabel,
  environmentWorkspaceLine,
  rememberEnvironment,
} from "../lib/environments";
import { useRemote } from "../lib/hooks";
import { Icon } from "./icons";
import { Button } from "./ui";

const BANNER = `                                  __    _
   ___   __  __  ____    ____    / _|  | |
  / _ \\  \\ \\/ / / ___|  / ___|  | |_   | |
  | | |   >  <  \\___ \\  \\___ \\  |  _|  | |__
  \\___/  /_/\\_\\ |____/  |____/  |_|    |____|`;

const DONE_KEY = "rally.startup.done";

export function startupComplete(): boolean {
  try {
    return localStorage.getItem(DONE_KEY) === "1";
  } catch {
    return false;
  }
}

export function StartupGate({ onContinue }: { onContinue: () => void }) {
  // Older servers without the environments route degrade to Local only.
  const { data: environments } = useRemote(
    () => listEnvironments().catch(() => [] as EnvironmentInfo[]),
    [],
    [],
  );
  const [selected, setSelected] = useState(() => {
    try {
      return localStorage.getItem(ENVIRONMENT_KEY) ?? "local";
    } catch {
      return "local";
    }
  });

  const remote = environments.filter((environment) => environment.kind !== "local");
  const options = [
    {
      id: "local",
      name: "Local",
      detail: "Workspace on this PC · providers configured here (control)",
      status: "connected" as const,
    },
    ...remote.map((environment) => ({
      id: environment.id,
      name: environment.name,
      detail: `${environmentWorkspaceLine(environment)} · providers stay on this PC`,
      status: environment.status,
    })),
  ];

  const continueToWorkspace = () => {
    try {
      localStorage.setItem(DONE_KEY, "1");
      rememberEnvironment(
        selected,
        options.find((option) => option.id === selected)?.name ?? selected,
      );
    } catch {
      // The gate still works for this session if storage is unavailable.
    }
    onContinue();
  };

  useEffect(() => {
    if (selected !== "local" && remote.length > 0 && !remote.some((m) => m.id === selected)) {
      setSelected("local");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [environments, selected]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Enter") {
        event.preventDefault();
        continueToWorkspace();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selected]);

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center overflow-y-auto bg-canvas p-6">
      <div className="w-full max-w-md">
        <pre className="overflow-x-auto text-center font-mono text-3xs leading-tight text-accent sm:text-xs">
          {BANNER}
        </pre>
        <div className="mt-8 rounded-xl border border-border bg-surface p-5">
          <h1 className="text-lg font-semibold tracking-tight text-foreground">Choose an environment</h1>
          <p className="mt-1 text-sm text-muted">Where should the workspace live? This PC stays the control machine — config and providers are configured here and never move. An environment only holds the files, sessions and execution.</p>

          <div className="mt-4 space-y-1.5">
            {options.map((option) => (
              <button
                key={option.id}
                type="button"
                onClick={() => setSelected(option.id)}
                className={`flex w-full items-center gap-3 rounded-lg border px-3 py-2.5 text-left outline-none ${
                  selected === option.id
                    ? "border-accent bg-accent/10"
                    : "border-border bg-canvas hover:border-muted"
                }`}
              >
                <span
                  className={`grid size-8 shrink-0 place-items-center rounded-lg ${
                    option.id === "local" ? "bg-accent text-onaccent" : "bg-canvas text-muted"
                  }`}
                >
                  <Icon name={option.id === "local" ? "monitor" : "terminal"} className="size-4" />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm font-medium text-foreground" title={option.name}>
                    {option.name}
                  </span>
                  <span className="block truncate text-sm text-muted">{option.detail}</span>
                  <span className="block text-11 text-muted">
                    {environmentStatusLabel(option.status)}
                  </span>
                </span>
                {selected === option.id && <Icon name="check" className="size-4 text-accent" />}
              </button>
            ))}
          </div>

          <div className="mt-5 flex items-center justify-between">
            <span className="text-xs text-muted">Press Enter to continue</span>
            <Button variant="primary" onClick={continueToWorkspace}>
              Continue
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
