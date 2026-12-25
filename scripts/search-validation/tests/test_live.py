"""Tests for live-comparison planning. No process is ever launched here."""

from __future__ import annotations

import json
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from search_validation.isolation import SafetyError  # noqa: E402
from search_validation.isolation import production_dirs  # noqa: E402
from search_validation.live import (  # noqa: E402
    build_spec,
    prepare,
    process_plan,
    rally_argv,
    replay_run,
    run_pair,
    verify_original_agent_unchanged,
    verify_run_copy_unchanged,
)
from search_validation.metrics import EXPECTED_MODEL, sha256_file  # noqa: E402

AGENT_TEXT = "# Fixture agent\n\nResearch carefully.\n"
PROMPT_TEXT = "Discuss the fixture idea and verify attributions.\n"


def completed_events() -> list[dict]:
    """A trace that looks fully completed: stop step plus final text."""
    return [
        {"type": "step_start", "timestamp": 1, "part": {"messageID": "m1"}},
        {
            "type": "step_finish",
            "timestamp": 2,
            "part": {
                "messageID": "m1",
                "reason": "stop",
                "cost": 0,
                "tokens": {"input": 1, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}},
            },
        },
        {"type": "text", "timestamp": 3, "part": {"messageID": "m1", "text": "final answer"}},
    ]


class LiveHarnessTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = Path(self._temp.name)
        self.binary = self.root / "rally"
        self.binary.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        self.binary.chmod(0o755)
        self.agent = self.root / "agent.md"
        self.agent.write_text(AGENT_TEXT, encoding="utf-8")
        self.agent_sha = sha256_file(self.agent)
        self.prompt = self.root / "prompt.txt"
        self.prompt.write_text(PROMPT_TEXT, encoding="utf-8")
        self.prompt_sha = sha256_file(self.prompt)
        self.runs = self.root / "runs"

    def tearDown(self) -> None:
        self._temp.cleanup()

    def spec(
        self,
        label: str = "baseline",
        prompt_path: Path | None = None,
        prompt_sha: str | None = None,
        credential_env_names: tuple[str, ...] = (),
    ):
        return build_spec(
            runs_root=self.runs,
            label=label,
            binary=self.binary,
            agent_source=self.agent,
            agent_sha256=self.agent_sha,
            prompt_source=prompt_path or self.prompt,
            prompt_sha256=prompt_sha or self.prompt_sha,
            model=EXPECTED_MODEL,
            credential_env_names=credential_env_names,
        )

    def test_spec_is_isolated(self) -> None:
        spec = self.spec()
        self.assertEqual(spec.model, EXPECTED_MODEL)
        self.assertEqual(spec.paths.root, (self.runs / "baseline").resolve())
        self.assertTrue(str(spec.paths.home).startswith(str(spec.paths.root)))

    def test_wrong_model_refused(self) -> None:
        with self.assertRaises(SafetyError):
            build_spec(
                runs_root=self.runs,
                label="baseline",
                binary=self.binary,
                agent_source=self.agent,
                agent_sha256=self.agent_sha,
                prompt_source=self.prompt,
                prompt_sha256=self.prompt_sha,
                model="openai/gpt-6-luna",
            )

    def test_wrong_prompt_hash_refused(self) -> None:
        with self.assertRaises(SafetyError):
            build_spec(
                runs_root=self.runs,
                label="baseline",
                binary=self.binary,
                agent_source=self.agent,
                agent_sha256=self.agent_sha,
                prompt_source=self.prompt,
                prompt_sha256="0" * 64,
                model=EXPECTED_MODEL,
            )

    def test_prepare_builds_sandbox_and_never_inherits_other_keys(self) -> None:
        # The credential is requested explicitly; anything else must stay out.
        spec = self.spec(credential_env_names=("OPENAI_API_KEY",))
        base_env = {
            "PATH": "/usr/bin",
            "OPENAI_API_KEY": "sk-secret-value",
            "ANTHROPIC_API_KEY": "other-secret-value",
        }
        prepared = prepare(
            spec,
            "philosophy-religion",
            base_env,
            bwrap_bin="/usr/bin/bwrap",
        )
        self.assertEqual(prepared.env["HOME"], str(spec.paths.home))
        self.assertEqual(prepared.env["OPENAI_API_KEY"], "sk-secret-value")
        self.assertNotIn("ANTHROPIC_API_KEY", prepared.env)
        self.assertEqual(prepared.inner_argv[1], "run")
        self.assertIn("--standalone", prepared.inner_argv)
        self.assertNotIn("serve", prepared.inner_argv)
        self.assertNotIn("--setenv", prepared.sandbox["argv"])
        for item in prepared.sandbox["argv"] + prepared.inner_argv:
            self.assertNotIn("sk-secret-value", item)
        # The secret is only in memory: nothing written under the run root holds it.
        for path in spec.paths.root.rglob("*"):
            if path.is_file():
                self.assertNotIn("sk-secret-value", path.read_text(encoding="utf-8", errors="ignore"))
                self.assertNotIn("other-secret-value", path.read_text(encoding="utf-8", errors="ignore"))

    def test_config_template_is_installed_into_the_isolated_config(self) -> None:
        spec = self.spec()
        template = self.root / "rally.json"
        template.write_text('{"provider": {"openai": {"options": {"apiKey": "{env:OPENAI_API_KEY}"}}}}', encoding="utf-8")
        prepared = prepare(
            spec,
            "philosophy-religion",
            {"PATH": "/usr/bin", "OPENAI_API_KEY": "sk-secret-value"},
            bwrap_bin="/usr/bin/bwrap",
            config_template=template,
        )
        self.assertIsNotNone(prepared.config_template)
        destination = Path(prepared.config_template["destination"])
        self.assertEqual(destination.read_text(encoding="utf-8"), template.read_text(encoding="utf-8"))
        self.assertEqual(stat.S_IMODE(destination.stat().st_mode), 0o600)
        self.assertFalse(prepared.config_template["content_logged"])
        self.assertNotIn(str(template.resolve()), str(spec.paths.home))

    def test_config_template_from_production_config_refused(self) -> None:
        spec = self.spec()
        with self.assertRaises(SafetyError):
            prepare(
                spec,
                "philosophy-religion",
                {"PATH": "/usr/bin"},
                bwrap_bin="/usr/bin/bwrap",
                config_template=production_dirs()["config"] / "rally.json",
            )

    def test_process_plan_shape(self) -> None:
        spec = self.spec(credential_env_names=("OPENAI_API_KEY",))
        prepared = prepare(
            spec,
            "philosophy-religion",
            {"PATH": "/usr/bin", "OPENAI_API_KEY": "sk-secret-value"},
            bwrap_bin="/usr/bin/bwrap",
        )
        plan = process_plan(prepared)
        self.assertEqual(plan["argv"], prepared.sandbox["argv"])
        self.assertIs(plan["stdin"], subprocess.DEVNULL)
        self.assertFalse(plan["shell"])
        self.assertTrue(plan["capture_output"])
        self.assertTrue(plan["text"])
        self.assertEqual(plan["cwd"], str(spec.paths.workspace))
        self.assertEqual(plan["timeout"], spec.timeout_s)
        self.assertEqual(plan["env"]["HOME"], str(spec.paths.home))
        self.assertEqual(plan["env"]["OPENAI_API_KEY"], "sk-secret-value")
        self.assertNotIn("sk-secret-value", " ".join(plan["argv"]))

    def test_cli_argv_matches_inspected_cli_shape(self) -> None:
        # Inspected in crates/rally/src/cli/spec.rs: `run` takes a variadic
        # message plus --model/--agent/--format, and --standalone is a global.
        argv = rally_argv(str(self.binary), "exact prompt words", "philosophy-religion", EXPECTED_MODEL)
        self.assertEqual(argv[0], str(self.binary))
        self.assertEqual(argv[1], "run")
        self.assertEqual(argv[2], "exact prompt words")
        self.assertEqual(argv[argv.index("--model") + 1], EXPECTED_MODEL)
        self.assertEqual(argv[argv.index("--agent") + 1], "philosophy-religion")
        self.assertEqual(argv[argv.index("--format") + 1], "json")
        self.assertIn("--standalone", argv)
        self.assertEqual(argv.count("exact prompt words"), 1)

    def _completed_trace(self) -> Path:
        path = self.root / "trace.jsonl"
        path.write_text(
            "".join(json.dumps(event) + "\n" for event in completed_events()),
            encoding="utf-8",
        )
        return path

    def test_process_failure_overrides_a_completed_trace(self) -> None:
        trace_path = self._completed_trace()
        spec = self.spec()
        for manifest in (
            {"exit_code": 1, "timed_out": False, "launch_failed": False, "reason": "nonzero"},
            {"exit_code": 0, "timed_out": True, "launch_failed": False, "reason": "timeout"},
            {"exit_code": "unknown", "timed_out": False, "launch_failed": True, "reason": "launch"},
        ):
            metrics = replay_run(spec, {"trace_path": str(trace_path), **manifest})
            self.assertEqual(metrics["run"]["trace_status"], "completed", manifest["reason"])
            self.assertEqual(metrics["run"]["status"], "failed", manifest["reason"])
            self.assertFalse(metrics["run"]["completed"], manifest["reason"])

    def test_clean_exit_keeps_a_completed_trace(self) -> None:
        trace_path = self._completed_trace()
        metrics = replay_run(
            self.spec(),
            {"trace_path": str(trace_path), "exit_code": 0, "timed_out": False, "launch_failed": False},
        )
        self.assertEqual(metrics["run"]["process_status"], "process_ok")
        self.assertEqual(metrics["run"]["status"], "completed")
        self.assertTrue(metrics["run"]["completed"])

    def test_run_copy_hash_is_reverified_after_execution(self) -> None:
        spec = self.spec()
        prepared = prepare(spec, "philosophy-religion", {"PATH": "/usr/bin"}, bwrap_bin="/usr/bin/bwrap")
        self.assertTrue(verify_run_copy_unchanged(prepared)["agent_copy_unchanged"])
        copy_path = Path(prepared.agent_copy["destination"])
        copy_path.chmod(0o644)
        copy_path.write_text("tampered\n", encoding="utf-8")
        with self.assertRaises(SafetyError):
            verify_run_copy_unchanged(prepared)

    def test_run_pair_refuses_shared_network_without_probe(self) -> None:
        baseline = self.spec("baseline")
        candidate = self.spec("candidate")
        with self.assertRaises(SafetyError):
            run_pair(baseline, candidate, "philosophy-religion", {"PATH": "/usr/bin"}, allow_live=True)
        self.assertFalse(baseline.paths.root.exists())

    def test_prepare_refuses_missing_credential_by_name_only(self) -> None:
        spec = build_spec(
            runs_root=self.runs,
            label="baseline",
            binary=self.binary,
            agent_source=self.agent,
            agent_sha256=self.agent_sha,
            prompt_source=self.prompt,
            prompt_sha256=self.prompt_sha,
            model=EXPECTED_MODEL,
            credential_env_names=("OPENAI_API_KEY",),
        )
        with self.assertRaises(SafetyError) as raised:
            prepare(spec, "philosophy-religion", {"PATH": "/usr/bin"}, bwrap_bin="/usr/bin/bwrap")
        self.assertIn("OPENAI_API_KEY", str(raised.exception))

    def test_run_pair_requires_explicit_opt_in(self) -> None:
        baseline = self.spec("baseline")
        candidate = self.spec("candidate")
        with self.assertRaises(SafetyError):
            run_pair(baseline, candidate, "philosophy-religion", {"PATH": "/usr/bin"}, allow_live=False)

    def test_run_pair_rejects_different_prompts_before_any_run(self) -> None:
        other_prompt = self.root / "other-prompt.txt"
        other_prompt.write_text("A different prompt.\n", encoding="utf-8")
        baseline = self.spec("baseline")
        candidate = self.spec(
            "candidate",
            prompt_path=other_prompt,
            prompt_sha=sha256_file(other_prompt),
        )
        with self.assertRaises(SafetyError):
            # A deliberately unusable bwrap path means that even a regression in
            # the check order could not launch a model call from this test.
            run_pair(
                baseline,
                candidate,
                "philosophy-religion",
                {"PATH": "/usr/bin"},
                allow_live=True,
                bwrap_bin="/nonexistent/bwrap",
            )

    def test_original_agent_change_is_detected(self) -> None:
        spec = self.spec()
        self.assertTrue(verify_original_agent_unchanged(spec)["unchanged"])
        self.agent.write_text(AGENT_TEXT + "changed\n", encoding="utf-8")
        with self.assertRaises(SafetyError):
            verify_original_agent_unchanged(spec)


if __name__ == "__main__":
    unittest.main()
