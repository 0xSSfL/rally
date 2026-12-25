#!/usr/bin/env python3
"""Opt-in baseline/candidate live comparison. Refuses to run without --allow-live.

Both sides use the exact same model, prompt hash and unchanged agent hash.
Each run gets its own HOME, XDG directories, database, output directory and
workspace. The host filesystem is read-only under bubblewrap; only the
harness-owned run root is writable. No production service is started.

Example plan (only runs when the human explicitly opts in)::

    python3 scripts/search-validation/run_comparison.py \
      --runs-dir /var/tmp/rally-search-comparison \
      --baseline-binary /path/to/pre-change/rally \
      --candidate-binary /path/to/worktree/target/release/rally \
      --agent-file ~/.config/rally/agent/philosophy-religion.md \
      --agent-name philosophy-religion \
      --agent-sha256 <64 hex chars> \
      --prompt-file /path/to/session-tmp/prompt.txt \
      --prompt-sha256 <64 hex chars> \
      --credential-env OPENAI_API_KEY \
      --source-vault /path/to/narrow/credential/dir \
      --allow-live

Without ``--allow-live`` this command exits 2 and does nothing.

Even with ``--allow-live``, shared host networking is refused unless
``--sandbox-probe`` supplies a complete no-model egress-probe result: a
read-only filesystem does not stop a run from reaching a local production
service over the network. ``--network isolated`` adds ``--unshare-net`` for
no-model probes only. No live call is made unless explicitly requested.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from search_validation.isolation import SafetyError  # noqa: E402
from search_validation.live import build_spec, run_pair  # noqa: E402
from search_validation.metrics import EXPECTED_MODEL  # noqa: E402


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--runs-dir", required=True, help="harness-owned absolute directory")
    parser.add_argument("--baseline-binary", required=True, help="pre-change rally binary")
    parser.add_argument("--candidate-binary", required=True, help="candidate rally binary")
    parser.add_argument("--agent-file", required=True, help="agent markdown file (read-only source)")
    parser.add_argument("--agent-name", required=True, help="agent name passed to rally run --agent")
    parser.add_argument("--agent-sha256", required=True, help="expected agent file hash")
    parser.add_argument("--prompt-file", required=True, help="exact historical prompt file (never copied)")
    parser.add_argument("--prompt-sha256", required=True, help="expected prompt hash")
    parser.add_argument("--model", default=EXPECTED_MODEL, help=f"must be exactly {EXPECTED_MODEL}")
    parser.add_argument("--credential-env", action="append", default=[], help="credential env var name to forward")
    parser.add_argument(
        "--extra-env",
        action="append",
        default=[],
        help="extra env name (allowed: RUST_LOG, RUST_BACKTRACE, NO_COLOR)",
    )
    parser.add_argument("--source-vault", help="narrow credential directory, mounted read-only")
    parser.add_argument("--bwrap", help="bubblewrap executable path")
    parser.add_argument(
        "--network",
        choices=("shared", "isolated"),
        default="shared",
        help="shared host networking needs a verified no-model egress probe; isolated adds --unshare-net",
    )
    parser.add_argument(
        "--sandbox-probe",
        help="JSON result of a real no-model sandbox/egress probe; required for shared networking",
    )
    parser.add_argument(
        "--config-template",
        help="run-local rally.json template (env references only; never production config)",
    )
    parser.add_argument("--timeout", type=int, default=3600, help="per-run timeout seconds")
    parser.add_argument("--baseline-usage-json", help="optional exported usage document for the baseline run")
    parser.add_argument("--candidate-usage-json", help="optional exported usage document for the candidate run")
    parser.add_argument("--allow-live", action="store_true", help="explicitly opt in to live model calls")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    if not args.allow_live:
        print("refused: live model calls are opt-in; pass --allow-live explicitly", file=sys.stderr)
        return 2
    sandbox_probe = None
    if args.sandbox_probe:
        probe_path = Path(args.sandbox_probe)
        try:
            sandbox_probe = json.loads(probe_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as error:
            print(f"refused: cannot read sandbox probe {probe_path}: {error}", file=sys.stderr)
            return 2
    try:
        baseline = build_spec(
            runs_root=args.runs_dir,
            label="baseline",
            binary=args.baseline_binary,
            agent_source=args.agent_file,
            agent_sha256=args.agent_sha256,
            prompt_source=args.prompt_file,
            prompt_sha256=args.prompt_sha256,
            model=args.model,
            credential_env_names=args.credential_env,
            timeout_s=args.timeout,
        )
        candidate = build_spec(
            runs_root=args.runs_dir,
            label="candidate",
            binary=args.candidate_binary,
            agent_source=args.agent_file,
            agent_sha256=args.agent_sha256,
            prompt_source=args.prompt_file,
            prompt_sha256=args.prompt_sha256,
            model=args.model,
            credential_env_names=args.credential_env,
            timeout_s=args.timeout,
        )
        result = run_pair(
            baseline=baseline,
            candidate=candidate,
            agent_name=args.agent_name,
            base_env=dict(os.environ),
            allow_live=True,
            source_vault=args.source_vault,
            bwrap_bin=args.bwrap,
            extra_env_names=args.extra_env,
            config_template=args.config_template,
            network=args.network,
            sandbox_probe=sandbox_probe,
            usage_json_by_label={
                label: path
                for label, path in (
                    ("baseline", args.baseline_usage_json),
                    ("candidate", args.candidate_usage_json),
                )
                if path
            },
        )
    except SafetyError as error:
        print(f"refused: {error}", file=sys.stderr)
        return 2
    json.dump(result, sys.stdout, ensure_ascii=False, indent=2)
    print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
