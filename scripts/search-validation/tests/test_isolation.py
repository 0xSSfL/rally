"""Tests for path isolation, environment hygiene and fail-closed sandboxing."""

from __future__ import annotations

import dataclasses
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from search_validation.isolation import (  # noqa: E402
    SafetyError,
    assert_isolated,
    assert_no_secrets_in_argv,
    assert_not_production_path,
    assert_source_vault,
    build_child_env,
    build_run_paths,
    bwrap_argv,
    prepare_agent_copy,
    production_dirs,
    rally_argv,
    redact_output,
    require_verified_egress,
    validate_egress_probe,
    validate_extra_args,
    validate_extra_env_names,
    validate_model,
    verify_file_hash,
)
from search_validation.metrics import EXPECTED_MODEL, sha256_file  # noqa: E402

AGENT_TEXT = "# Agent\n\nRead sources carefully.\n"


class ModelTests(unittest.TestCase):
    def test_exact_model_accepted(self) -> None:
        result = validate_model(EXPECTED_MODEL)
        self.assertTrue(result["exact_match"])
        self.assertEqual(result["reasoning_variant"], "max")

    def test_other_models_refused(self) -> None:
        for model in ("openai/gpt-6-luna", "openai/gpt-6-luna#xhigh", "opencode/subq-savant-1.4-free#max"):
            with self.assertRaises(SafetyError):
                validate_model(model)


class RunPathTests(unittest.TestCase):
    def test_layout_is_under_the_run_root(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "baseline")
            self.assertTrue(str(paths.home).startswith(str(paths.root)))
            self.assertTrue(str(paths.db).startswith(str(paths.data)))
            self.assertTrue(str(paths.workspace).startswith(str(paths.root)))
            self.assertNotEqual(paths.home, Path.home())
            env = paths.env_overrides()
            self.assertEqual(env["HOME"], str(paths.home))
            self.assertEqual(env["XDG_CONFIG_HOME"], str(paths.config))
            self.assertEqual(env["XDG_DATA_HOME"], str(paths.data))
            self.assertEqual(env["TMPDIR"], str(paths.tmp))

    def test_production_runs_root_refused(self) -> None:
        with self.assertRaises(SafetyError):
            build_run_paths(Path.home() / ".config" / "rally" / "runs", "baseline")

    def test_invalid_labels_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            for label in ("Baseline", "../escape", "", "a b"):
                with self.assertRaises(SafetyError):
                    build_run_paths(Path(tmp), label)

    def test_home_cannot_be_the_real_home(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "x")
            bad = dataclasses.replace(paths, home=Path.home())
            with self.assertRaises(SafetyError):
                assert_isolated(bad)

    def test_data_cannot_point_at_production(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "x")
            bad = dataclasses.replace(paths, data=production_dirs()["data"])
            with self.assertRaises(SafetyError):
                assert_isolated(bad)


class ChildEnvTests(unittest.TestCase):
    def test_only_named_credentials_are_forwarded(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "x")
            base = {
                "PATH": "/usr/bin",
                "OPENAI_API_KEY": "sk-secret",
                "ANTHROPIC_API_KEY": "other-secret",
                "XDG_CONFIG_HOME": "/production/config",
            }
            env, missing = build_child_env(paths, base, credential_env_names=("OPENAI_API_KEY",))
            self.assertEqual(env["OPENAI_API_KEY"], "sk-secret")
            self.assertNotIn("ANTHROPIC_API_KEY", env)
            self.assertEqual(env["XDG_CONFIG_HOME"], str(paths.config))
            self.assertEqual(missing, [])

    def test_missing_credential_is_named_not_invented(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "x")
            env, missing = build_child_env(paths, {"PATH": "/usr/bin"}, credential_env_names=("OPENAI_API_KEY",))
            self.assertEqual(missing, ["OPENAI_API_KEY"])
            self.assertNotIn("OPENAI_API_KEY", env)

    def test_unrequested_provider_key_is_never_inherited(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "x")
            env, _ = build_child_env(paths, {"OPENAI_API_KEY": "sk-secret"})
            self.assertNotIn("OPENAI_API_KEY", env)


class AgentCopyTests(unittest.TestCase):
    def test_copy_is_byte_exact_read_only_and_source_untouched(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "agent.md"
            source.write_text(AGENT_TEXT, encoding="utf-8")
            expected = sha256_file(source)
            result = prepare_agent_copy(source, expected, Path(tmp) / "home" / ".config", "fixture-agent")
            destination = Path(result["destination"])
            self.assertEqual(destination.read_text(encoding="utf-8"), AGENT_TEXT)
            self.assertEqual(stat.S_IMODE(destination.stat().st_mode), 0o444)
            self.assertEqual(sha256_file(source), expected)
            self.assertFalse(result["source_opened_for_write"])

    def test_wrong_hash_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "agent.md"
            source.write_text(AGENT_TEXT, encoding="utf-8")
            with self.assertRaises(SafetyError):
                prepare_agent_copy(source, "0" * 64, Path(tmp) / "config", "fixture-agent")

    def test_verify_file_hash_detects_change(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "agent.md"
            source.write_text(AGENT_TEXT, encoding="utf-8")
            expected = sha256_file(source)
            source.write_text(AGENT_TEXT + "changed\n", encoding="utf-8")
            with self.assertRaises(SafetyError):
                verify_file_hash(source, expected, "agent")


class ProductionInputPathTests(unittest.TestCase):
    def test_production_input_path_refused(self) -> None:
        with self.assertRaises(SafetyError):
            assert_not_production_path(production_dirs()["config"] / "rally.json", "template")

    def test_regular_input_path_accepted(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "rally.json"
            path.write_text("{}", encoding="utf-8")
            self.assertEqual(assert_not_production_path(path, "template"), path.resolve())


class SourceVaultTests(unittest.TestCase):
    def test_narrow_vault_accepted(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            vault = Path(tmp) / "vault"
            vault.mkdir()
            self.assertEqual(assert_source_vault(vault), vault.resolve())

    def test_rally_data_directory_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake_home = Path(tmp) / "home"
            data = fake_home / ".local" / "share" / "rally"
            data.mkdir(parents=True)
            with self.assertRaises(SafetyError):
                assert_source_vault(data, home=fake_home)

    def test_vault_containing_the_user_database_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            vault = Path(tmp) / "vault"
            vault.mkdir()
            (vault / "rally.db").write_text("not a real db", encoding="utf-8")
            with self.assertRaises(SafetyError):
                assert_source_vault(vault)


class ExtraArgumentTests(unittest.TestCase):
    def test_no_extra_arguments_is_valid(self) -> None:
        validate_extra_args([])

    def test_reserved_arguments_refused(self) -> None:
        for arguments in (
            ["--model", "x"],
            ["-m", "x"],
            ["--agent", "a"],
            ["--format", "json"],
            ["--session", "s"],
            ["--standalone"],
            ["--server", "http://localhost:1"],
            ["--directory", "/"],
        ):
            with self.assertRaises(SafetyError):
                validate_extra_args(arguments)

    def test_positional_argument_refused(self) -> None:
        with self.assertRaises(SafetyError):
            validate_extra_args(["more prompt words"])

    def test_non_reserved_flag_also_refused(self) -> None:
        with self.assertRaises(SafetyError):
            validate_extra_args(["--temperature", "1"])


class ExtraEnvTests(unittest.TestCase):
    def test_reserved_env_names_refused(self) -> None:
        for name in ("OPENAI_BASE_URL", "XDG_CONFIG_HOME", "RALLY_SERVER", "HOME", "OPENCODE_CONFIG"):
            with self.assertRaises(SafetyError):
                validate_extra_env_names([name])

    def test_other_extra_env_refused(self) -> None:
        with self.assertRaises(SafetyError):
            validate_extra_env_names(["SOME_VAR"])

    def test_safe_extra_env_is_forwarded(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "x")
            env, _ = build_child_env(paths, {"PATH": "/usr/bin", "NO_COLOR": "1"}, extra_env_names=("NO_COLOR",))
            self.assertEqual(env["NO_COLOR"], "1")

    def test_build_child_env_refuses_reserved_extra_env(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = build_run_paths(Path(tmp) / "runs", "x")
            with self.assertRaises(SafetyError):
                build_child_env(
                    paths,
                    {"OPENAI_BASE_URL": "http://localhost:1"},
                    extra_env_names=("OPENAI_BASE_URL",),
                )


class EgressTests(unittest.TestCase):
    def valid_probe(self) -> dict:
        return {
            "backend": "bubblewrap",
            "network_egress": "provider_only",
            "production_service_reachable": False,
            "writes_outside_run_root": False,
            "model_calls": 0,
            "verified_at": "2026-12-20",
            "commands": ["bwrap --ro-bind / / ... /bin/sh -c probe"],
        }

    def test_missing_probe_blocks_shared_network(self) -> None:
        with self.assertRaises(SafetyError):
            require_verified_egress({"network": "shared (provider egress; local services reachable)"}, None)

    def test_incomplete_probe_blocks(self) -> None:
        for key, value in (
            ("backend", "none"),
            ("network_egress", "open"),
            ("production_service_reachable", True),
            ("writes_outside_run_root", True),
            ("model_calls", 1),
            ("model_calls", False),
            ("verified_at", ""),
            ("commands", []),
        ):
            payload = self.valid_probe()
            payload[key] = value
            self.assertFalse(validate_egress_probe(payload)["verified"], key)

    def test_valid_probe_allows_shared_network(self) -> None:
        result = require_verified_egress({"network": "shared"}, self.valid_probe())
        self.assertTrue(result["allowed"])
        self.assertFalse(result["probe"]["reverified_by_harness"])

    def test_isolated_network_needs_no_probe(self) -> None:
        self.assertTrue(require_verified_egress({"network": "isolated (no egress)"}, None)["allowed"])


class SandboxTests(unittest.TestCase):
    def _paths(self, tmp: str):
        return build_run_paths(Path(tmp) / "runs", "baseline")

    def test_refuses_to_run_without_bwrap(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = self._paths(tmp)
            with mock.patch("search_validation.isolation.shutil.which", return_value=None):
                with self.assertRaises(SafetyError):
                    bwrap_argv(paths, ["/bin/true"])

    def test_only_the_run_root_is_writable(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = self._paths(tmp)
            sandbox = bwrap_argv(
                paths,
                ["/bin/true"],
                bwrap_bin="/usr/bin/bwrap",
            )
            argv = sandbox["argv"]
            self.assertEqual(argv[0], "/usr/bin/bwrap")
            self.assertIn("--ro-bind", argv)
            self.assertNotIn("--setenv", argv)
            self.assertEqual(sandbox["isolation"]["writable_paths"], [str(paths.root)])
            self.assertEqual(argv[argv.index("--") + 1 :], ["/bin/true"])
            self.assertNotIn("serve", argv)
            # Host root is mounted read-only before the single writable bind.
            self.assertLess(argv.index("--ro-bind"), argv.index("--bind"))

    def test_source_vault_is_read_only(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = self._paths(tmp)
            vault = Path(tmp) / "vault"
            vault.mkdir()
            sandbox = bwrap_argv(
                paths,
                ["/bin/true"],
                source_vault=vault,
                bwrap_bin="/usr/bin/bwrap",
            )
            self.assertNotIn(str(vault.resolve()), sandbox["isolation"]["writable_paths"])
            self.assertEqual(sandbox["isolation"]["source_vault"], str(vault.resolve()))
            self.assertEqual(sandbox["isolation"]["source_vault_access"], "read-only via root read-only bind")

    def test_isolated_network_adds_unshare_net(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = self._paths(tmp)
            sandbox = bwrap_argv(paths, ["/bin/true"], bwrap_bin="/usr/bin/bwrap", network="isolated")
            self.assertIn("--unshare-net", sandbox["argv"])
            self.assertTrue(sandbox["isolation"]["network"].startswith("isolated"))

    def test_shared_network_is_explicitly_not_isolated(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = self._paths(tmp)
            sandbox = bwrap_argv(paths, ["/bin/true"], bwrap_bin="/usr/bin/bwrap")
            self.assertNotIn("--unshare-net", sandbox["argv"])
            self.assertTrue(sandbox["isolation"]["network"].startswith("shared"))

    def test_unknown_network_mode_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = self._paths(tmp)
            with self.assertRaises(SafetyError):
                bwrap_argv(paths, ["/bin/true"], bwrap_bin="/usr/bin/bwrap", network="host")

    def test_run_config_is_read_only_bound_when_present(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            paths = self._paths(tmp)
            agent_dir = paths.config / "rally" / "agent"
            agent_dir.mkdir(parents=True)
            (agent_dir / "a.md").write_text("agent", encoding="utf-8")
            sandbox = bwrap_argv(paths, ["/bin/true"], bwrap_bin="/usr/bin/bwrap")
            self.assertEqual(sandbox["isolation"]["read_only_binds"], [str(paths.config / "rally")])
            # One ro-bind for the host root, one for the run-local config.
            self.assertEqual(sandbox["argv"].count("--ro-bind"), 2)

    def test_rally_argv_is_one_shot_private_server(self) -> None:
        argv = rally_argv("/path/rally", "exact prompt", "philosophy-religion", EXPECTED_MODEL)
        self.assertIn("--standalone", argv)
        self.assertNotIn("serve", argv)
        self.assertEqual(argv[1], "run")
        self.assertEqual(argv[2], "exact prompt")

    def test_rally_argv_refuses_wrong_model_and_empty_prompt(self) -> None:
        with self.assertRaises(SafetyError):
            rally_argv("/path/rally", "prompt", "agent", "openai/gpt-6-luna")
        with self.assertRaises(SafetyError):
            rally_argv("/path/rally", "   ", "agent", EXPECTED_MODEL)
        with self.assertRaises(SafetyError):
            rally_argv("/path/rally", "prompt", "../agent", EXPECTED_MODEL)

    def test_output_redaction(self) -> None:
        env = {"OPENAI_API_KEY": "sk-secret"}
        text = "failed https://user:pass@example.org with sk-secret"
        redacted = redact_output(text, env, ["OPENAI_API_KEY"])
        self.assertNotIn("sk-secret", redacted)
        self.assertNotIn("user:pass", redacted)
        self.assertIn("[REDACTED]", redacted)

    def test_secret_in_argv_is_refused_without_echoing_it(self) -> None:
        env = {"OPENAI_API_KEY": "sk-secret"}
        with self.assertRaises(SafetyError) as raised:
            assert_no_secrets_in_argv(["/bin/true", "sk-secret"], env, ["OPENAI_API_KEY"])
        self.assertNotIn("sk-secret", str(raised.exception))
        assert_no_secrets_in_argv(["/bin/true", "--flag"], env, ["OPENAI_API_KEY"])


if __name__ == "__main__":
    unittest.main()
