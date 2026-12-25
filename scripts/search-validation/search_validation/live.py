"""Opt-in baseline/candidate orchestration for comparable end-to-end runs.

This module is *not* run automatically. It performs live model calls only
when the caller explicitly passes ``allow_live=True`` and every fail-closed
check in :mod:`isolation` passes. The single process launch is in
:func:`execute`; everything else is pure planning, so the dangerous part is
small and testable without a network.

Both runs use the same model string, the same exact prompt, and a byte-exact
copy of the same agent file. Each run gets its own HOME, XDG directories,
database, output directory and workspace under a harness-owned root.
"""

from __future__ import annotations

import os
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Mapping, Sequence

from . import compare, historical
from .isolation import (
    RunPaths,
    SafetyError,
    assert_isolated,
    assert_no_secrets_in_argv,
    assert_not_production_path,
    assert_source_vault,
    build_child_env,
    build_run_paths,
    bwrap_argv,
    prepare_agent_copy,
    rally_argv,
    redact_output,
    require_verified_egress,
    validate_model,
    verify_file_hash,
)
from .metrics import UNKNOWN, sha256_file, sha256_text, write_json


@dataclass(frozen=True)
class RunSpec:
    label: str
    binary: Path
    paths: RunPaths
    agent_source: Path
    agent_sha256: str
    prompt: str
    prompt_source: Path
    prompt_sha256: str
    model: str
    credential_env_names: tuple[str, ...] = ()
    timeout_s: int = 3600
    extra_args: tuple[str, ...] = ()


@dataclass
class PreparedRun:
    spec: RunSpec
    inner_argv: list[str]
    env: dict[str, str]
    sandbox: dict[str, Any]
    agent_copy: dict[str, Any] = field(default_factory=dict)
    config_template: dict[str, Any] | None = None


def build_spec(
    runs_root: str | Path,
    label: str,
    binary: str | Path,
    agent_source: str | Path,
    agent_sha256: str,
    prompt_source: str | Path,
    prompt_sha256: str,
    model: str,
    credential_env_names: Sequence[str] = (),
    timeout_s: int = 3600,
    extra_args: Sequence[str] = (),
) -> RunSpec:
    """Validate every fixed input before any run directory is touched."""
    validate_model(model)
    binary_path = Path(binary)
    if not binary_path.is_file():
        raise SafetyError(f"rally binary does not exist: {binary_path}")
    agent_path = Path(agent_source)
    verify_file_hash(agent_path, agent_sha256, "agent")
    prompt_path = Path(prompt_source)
    verify_file_hash(prompt_path, prompt_sha256, "prompt")
    prompt = prompt_path.read_text(encoding="utf-8")
    if not prompt.strip():
        raise SafetyError("prompt file is empty")
    if timeout_s <= 0:
        raise SafetyError("timeout must be positive")
    paths = build_run_paths(runs_root, label)
    return RunSpec(
        label=label,
        binary=binary_path,
        paths=paths,
        agent_source=agent_path,
        agent_sha256=agent_sha256,
        prompt=prompt,
        prompt_source=prompt_path,
        prompt_sha256=prompt_sha256,
        model=model,
        credential_env_names=tuple(credential_env_names),
        timeout_s=timeout_s,
        extra_args=tuple(extra_args),
    )


def install_config_template(template: str | Path, config_dir: str | Path) -> dict[str, Any]:
    """Copy a run-local provider config into the isolated config directory.

    The template must not come from rally's production config. It should
    reference credentials as ``{env:NAME}``; literal secrets are the caller's
    responsibility and are never logged here.
    """
    source = assert_not_production_path(template, "config template")
    if not source.is_file():
        raise SafetyError(f"config template does not exist: {source}")
    payload = source.read_text(encoding="utf-8")
    if not payload.strip():
        raise SafetyError("config template is empty")
    destination = Path(config_dir) / "rally" / "rally.json"
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(payload, encoding="utf-8")
    destination.chmod(0o600)
    return {
        "source": str(source),
        "destination": str(destination),
        "sha256": sha256_text(payload),
        "content_logged": False,
        "contains_literal_secret_checked": False,
    }


def prepare(
    spec: RunSpec,
    agent_name: str,
    base_env: Mapping[str, str],
    source_vault: str | Path | None = None,
    bwrap_bin: str | None = None,
    extra_env_names: Sequence[str] = (),
    config_template: str | Path | None = None,
    network: str = "shared",
) -> PreparedRun:
    """Build the sandboxed command; refuse if any precondition is unmet."""
    assert_isolated(spec.paths)
    if source_vault is not None:
        assert_source_vault(source_vault)
    agent_copy = prepare_agent_copy(
        spec.agent_source,
        spec.agent_sha256,
        spec.paths.config,
        agent_name,
    )
    template_info = install_config_template(config_template, spec.paths.config) if config_template else None
    env, missing_credentials = build_child_env(
        spec.paths,
        base_env,
        credential_env_names=spec.credential_env_names,
        extra_env_names=extra_env_names,
    )
    if missing_credentials:
        raise SafetyError(
            "requested credential environment variables are not set: "
            + ", ".join(missing_credentials)
            + " (names only; values are never read from disk)"
        )
    inner = rally_argv(spec.binary, spec.prompt, agent_name, spec.model, spec.extra_args)
    sandbox = bwrap_argv(
        spec.paths,
        inner,
        source_vault=source_vault,
        bwrap_bin=bwrap_bin,
        network=network,
    )
    assert_no_secrets_in_argv(sandbox["argv"], env, spec.credential_env_names)
    assert_no_secrets_in_argv(inner, env, spec.credential_env_names)
    return PreparedRun(
        spec=spec,
        inner_argv=inner,
        env=env,
        sandbox=sandbox,
        agent_copy=agent_copy,
        config_template=template_info,
    )


def _materialize_dirs(paths: RunPaths) -> None:
    for target in paths.writable_targets().values():
        if target.suffix:
            target.parent.mkdir(parents=True, exist_ok=True)
        else:
            target.mkdir(parents=True, exist_ok=True)


def process_plan(prepared: PreparedRun) -> dict[str, Any]:
    """Pure description of the single process launch.

    Tests assert the real launch shape here (argv, sanitised env, cwd, stdin,
    timeout) without starting anything.
    """
    child_env = dict(prepared.env)
    child_env.setdefault("PATH", os.environ.get("PATH", "/usr/bin:/bin"))
    return {
        "argv": list(prepared.sandbox["argv"]),
        "env": child_env,
        "cwd": str(prepared.spec.paths.workspace),
        "stdin": subprocess.DEVNULL,
        "capture_output": True,
        "text": True,
        "timeout": prepared.spec.timeout_s,
        "shell": False,
    }


def execute(prepared: PreparedRun, sandbox_probe: Mapping[str, Any] | None = None) -> dict[str, Any]:
    """Run one prepared command. Opt-in live use only.

    The child environment is the sanitised environment built in
    :func:`prepare`, passed through the process environment (never through
    bwrap arguments, so credential values stay out of the command line).
    Stdin is ``DEVNULL``, so the run cannot read inherited prompt bytes.
    Stdout is the JSONL trace, stderr is redacted before it is written. A
    timeout or non-zero exit is recorded as a failure, never as a completed
    run.

    Shared host networking is not isolated by the filesystem sandbox, so this
    refuses unless the network is isolated or a no-model egress probe artifact
    is supplied and complete (see :func:`require_verified_egress`).
    """
    spec = prepared.spec
    egress = require_verified_egress(prepared.sandbox["isolation"], sandbox_probe)
    _materialize_dirs(spec.paths)
    started = time.monotonic()
    timed_out = False
    launch_failed = False
    stdout = ""
    stderr = ""
    exit_code: Any = UNKNOWN
    plan = process_plan(prepared)
    argv = plan.pop("argv")
    try:
        completed = subprocess.run(argv, **plan)
        stdout = completed.stdout
        stderr = completed.stderr
        exit_code = completed.returncode
    except subprocess.TimeoutExpired as expired:
        timed_out = True
        stdout = expired.stdout or ""
        stderr = expired.stderr or ""
        if isinstance(stdout, bytes):
            stdout = stdout.decode("utf-8", "replace")
        if isinstance(stderr, bytes):
            stderr = stderr.decode("utf-8", "replace")
        exit_code = UNKNOWN
    except OSError as error:
        launch_failed = True
        stderr = f"sandbox launch failed: {error}"
        exit_code = UNKNOWN
    duration_ms = int((time.monotonic() - started) * 1000)
    trace_path = spec.paths.output / "trace.jsonl"
    trace_path.write_text(stdout, encoding="utf-8")
    trace_path.chmod(0o600)
    stderr_path = spec.paths.logs / "stderr.log"
    stderr_path.parent.mkdir(parents=True, exist_ok=True)
    stderr_path.write_text(
        redact_output(stderr, prepared.env, spec.credential_env_names),
        encoding="utf-8",
    )
    stderr_path.chmod(0o600)
    manifest = {
        "label": spec.label,
        "exit_code": exit_code,
        "timed_out": timed_out,
        "launch_failed": launch_failed,
        "duration_ms": duration_ms,
        "trace_path": str(trace_path),
        "trace_sha256": sha256_file(trace_path),
        "stderr_path": str(stderr_path),
        "completed": False,
        "completion_basis": "re-evaluated by the replay from the recorded trace",
        "model": spec.model,
        "prompt_sha256": spec.prompt_sha256,
        "agent_sha256": spec.agent_sha256,
        "credentials_logged": False,
        "command_logged": False,
        "agent_copy": prepared.agent_copy,
        "config_template": prepared.config_template,
        "egress_gate": egress,
        "isolation": prepared.sandbox["isolation"],
    }
    write_json(spec.paths.output / "run-manifest.json", manifest)
    return manifest


def verify_original_agent_unchanged(spec: RunSpec) -> dict[str, Any]:
    current = sha256_file(spec.agent_source)
    if current != spec.agent_sha256:
        raise SafetyError(
            f"original agent file changed during the run: expected {spec.agent_sha256}, got {current}"
        )
    return {"path": str(spec.agent_source), "sha256": current, "unchanged": True}


def process_status(manifest: Mapping[str, Any]) -> dict[str, Any]:
    """Aggregate process disposition from the real run manifest."""
    if manifest.get("launch_failed") is True:
        return {"status": "failed", "reason": "sandbox launch failed"}
    if manifest.get("timed_out") is True:
        return {"status": "failed", "reason": "process timed out"}
    exit_code = manifest.get("exit_code")
    if exit_code != 0:
        return {"status": "failed", "reason": f"process exit code {exit_code!r}"}
    return {"status": "process_ok", "reason": "process exit code 0"}


def replay_run(
    spec: RunSpec,
    manifest: Mapping[str, Any],
    usage_json: str | Path | None = None,
) -> dict[str, Any]:
    """Replay a trace, then gate its status on the real process manifest.

    A trace can look complete (final text, stop step) even when the process
    exited non-zero or timed out. The process disposition overrides it.
    """
    metrics = historical.replay(
        trace_path=manifest["trace_path"],
        usage_path=usage_json,
        model=spec.model,
        prompt_path=spec.prompt_source,
        agent_path=spec.agent_source,
    )
    process = process_status(manifest)
    trace_status = metrics["run"]["status"]
    effective = "failed" if process["status"] != "process_ok" else trace_status
    metrics["run"]["trace_status"] = trace_status
    metrics["run"]["process_status"] = process["status"]
    metrics["run"]["process_reason"] = process["reason"]
    metrics["run"]["status"] = effective
    metrics["run"]["completed"] = effective == "completed"
    metrics["run"]["status_gate"] = (
        "completed requires both a complete-looking trace and process exit 0; "
        "a nonzero exit, timeout or launch failure always fails the run"
    )
    return metrics


def verify_run_copy_unchanged(prepared: PreparedRun) -> dict[str, Any]:
    """Re-verify the run-local agent/config copies after execution."""
    destination = Path(prepared.agent_copy["destination"])
    current = sha256_file(destination)
    if current != prepared.spec.agent_sha256:
        raise SafetyError(
            f"run-local agent copy changed during execution: expected {prepared.spec.agent_sha256}, got {current}"
        )
    template = prepared.config_template
    template_unchanged: Any = UNKNOWN
    if template:
        template_current = sha256_file(Path(template["destination"]))
        template_unchanged = template_current == template["sha256"]
        if not template_unchanged:
            raise SafetyError("run-local config template changed during execution")
    return {
        "agent_copy_sha256": current,
        "agent_copy_unchanged": True,
        "config_template_unchanged": template_unchanged,
    }


def run_pair(
    baseline: RunSpec,
    candidate: RunSpec,
    agent_name: str,
    base_env: Mapping[str, str],
    allow_live: bool,
    source_vault: str | Path | None = None,
    bwrap_bin: str | None = None,
    extra_env_names: Sequence[str] = (),
    usage_json_by_label: Mapping[str, str | Path] | None = None,
    config_template: str | Path | None = None,
    network: str = "shared",
    sandbox_probe: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Run baseline then candidate, replay both, and write an unapproved comparison.

    ``allow_live`` must be true; there is no implicit path that runs a model.
    Shared host networking also reaches local services, so the run is refused
    unless the network is isolated or a complete no-model egress probe is
    supplied. The comparison never carries a quality gate of its own: a human
    must fill the generated template, and efficiency claims stay blocked
    until then.
    """
    if not allow_live:
        raise SafetyError("live model calls are opt-in: pass --allow-live explicitly")
    if baseline.label == candidate.label:
        raise SafetyError("baseline and candidate need distinct run labels")
    if baseline.model != candidate.model:
        raise SafetyError("baseline and candidate must use the same model")
    if baseline.prompt_sha256 != candidate.prompt_sha256:
        raise SafetyError("baseline and candidate must use the same exact prompt")
    if baseline.agent_sha256 != candidate.agent_sha256:
        raise SafetyError("baseline and candidate must use the same unchanged agent")
    egress_gate = require_verified_egress(
        {"network": "isolated" if network == "isolated" else "shared"}, sandbox_probe
    )
    usage_json_by_label = usage_json_by_label or {}
    for spec in (baseline, candidate):
        if spec.paths.root.exists() and any(spec.paths.root.iterdir()):
            raise SafetyError(
                f"run directory {spec.paths.root} already has content; "
                "refusing to overwrite earlier evidence"
            )
    results: dict[str, Any] = {"runs": {}, "comparison": None, "egress_gate": egress_gate}
    metrics_by_label: dict[str, dict[str, Any]] = {}
    for spec in (baseline, candidate):
        prepared = prepare(
            spec,
            agent_name,
            base_env,
            source_vault=source_vault,
            bwrap_bin=bwrap_bin,
            extra_env_names=extra_env_names,
            config_template=config_template,
            network=network,
        )
        manifest = execute(prepared, sandbox_probe=sandbox_probe)
        unchanged = verify_original_agent_unchanged(spec)
        copy_check = verify_run_copy_unchanged(prepared)
        metrics = replay_run(spec, manifest, usage_json_by_label.get(spec.label))
        metrics["run_manifest"] = manifest
        metrics["original_agent_check"] = unchanged
        metrics["run_copy_check"] = copy_check
        metrics_path = spec.paths.output / "metrics.json"
        write_json(metrics_path, metrics)
        # Path is added only to the in-memory copy used by the comparison; the
        # written metrics document stays free of harness-local bookkeeping.
        metrics_by_label[spec.label] = dict(metrics, _source_path=str(metrics_path))
        results["runs"][spec.label] = {
            "manifest": manifest,
            "metrics_path": str(metrics_path),
            "agent_unchanged": unchanged,
            "run_copy_unchanged": copy_check,
        }
    comparison = compare.compare(
        metrics_by_label[baseline.label],
        metrics_by_label[candidate.label],
        quality_gate=None,
    )
    results["comparison"] = comparison
    results_root = baseline.paths.root.parent / "comparison"
    write_json(results_root / "comparison.json", comparison)
    write_json(results_root / "quality-gate.template.json", compare.quality_gate_template())
    return results
