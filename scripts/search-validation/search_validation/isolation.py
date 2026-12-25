"""Isolation and fail-closed safety checks for an opt-in live comparison.

No function in this module starts a process. ``live.py`` does exactly one
``subprocess.run`` after every check here has passed.

The isolation model is deliberately blunt: bubblewrap makes the entire host
filesystem read-only, hides rally's own production config/data/state/cache
behind empty in-sandbox mounts, then binds a single harness-owned run
directory writable over itself. Every writable target (HOME, XDG dirs,
database, output, workspace, temp) lives inside that directory. A run
therefore cannot write to production rally config, rally data, Obsidian, or
anything else outside it, and cannot read the user's rally database at all,
even if a command is wrong.

The filesystem sandbox does **not** isolate the network. A live comparison
needs provider egress, and shared host networking also reaches any local
service, so a read-only filesystem alone does not prove that a production
service cannot be driven remotely. ``network="isolated"`` adds
``--unshare-net`` for no-model probes; live execution on shared networking is
gated on a verified no-model egress probe
(:func:`require_verified_egress`).
"""

from __future__ import annotations

import re
import shutil
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterable, Mapping, Sequence

from .metrics import EXPECTED_MODEL, UNKNOWN, redact, redact_url_credentials, sha256_file

LABEL_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")

# Environment variables copied into the sandbox unless the caller names more.
BASE_ENV_ALLOWLIST = (
    "PATH",
    "LANG",
    "LC_ALL",
    "TERM",
    "TZ",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
)

# Never inherited implicitly, even if present in the parent environment.
NEVER_INHERIT_PREFIXES = ("OPENAI_", "ANTHROPIC_", "GOOGLE_", "FIRECRAWL_", "EXA_", "TAVILY_", "PARALLEL_")

# Extra arguments could change the comparison identity or the service used.
RESERVED_RUN_ARGS = frozenset(
    {
        "--model",
        "-m",
        "--agent",
        "--prompt",
        "--session",
        "-s",
        "--continue",
        "-c",
        "--fork",
        "--file",
        "-f",
        "--server",
        "--standalone",
        "--print-logs",
        "--worktree",
        "-w",
        "--title",
        "--format",
        "--archived",
        "--thinking",
        "--directory",
        "--config",
        "--attach",
        "--permission",
    }
)

# Extra environment names could redirect auth, config or the service.
RESERVED_ENV_NAMES = frozenset(
    {"HOME", "PATH", "PWD", "SHELL", "TMPDIR", "USER", "LOGNAME", "SSH_AUTH_SOCK"}
)
RESERVED_ENV_PREFIXES = (
    "OPENAI_",
    "ANTHROPIC_",
    "GOOGLE_",
    "OPENCODE_",
    "RALLY_",
    "XDG_",
    "FIRECRAWL_",
    "EXA_",
    "TAVILY_",
    "PARALLEL_",
)

NETWORK_MODES = ("shared", "isolated")

# Extra environment is limited to harmless, non-routing names.
EXTRA_ENV_ALLOWLIST = frozenset({"RUST_LOG", "RUST_BACKTRACE", "NO_COLOR"})

WRITABLE_TARGET_KEYS = ("home", "config", "data", "state", "cache", "tmp", "db", "output", "workspace")


class SafetyError(RuntimeError):
    """A fail-closed refusal: the run must not start."""


def production_dirs(home: str | Path | None = None) -> dict[str, Path]:
    base = Path(home) if home is not None else Path.home()
    return {
        "config": base / ".config" / "rally",
        "data": base / ".local" / "share" / "rally",
        "state": base / ".local" / "state" / "rally",
        "cache": base / ".cache" / "rally",
    }


def _is_within(path: Path, parent: Path) -> bool:
    try:
        path.relative_to(parent)
        return True
    except ValueError:
        return False


def assert_not_production_path(path: str | Path, role: str) -> Path:
    """Refuse an input that lives in rally's production directories.

    Used for run-local inputs such as a provider config template. The agent
    file is the one deliberate exception: it is read-only and hash-pinned.
    """
    resolved = Path(path).expanduser().resolve()
    for name, directory in production_dirs().items():
        directory = directory.resolve()
        if resolved == directory or _is_within(resolved, directory):
            raise SafetyError(
                f"{role} must not come from rally's production {name} directory {directory}; "
                "write a run-local file instead"
            )
    return resolved


def validate_extra_args(extra_args: Sequence[str]) -> None:
    """Refuse extra CLI arguments that could change identity or service.

    The comparable run has no need for extra arguments. Reserved ones get a
    specific message; anything else is refused too, because an arbitrary flag
    is an unreviewed comparison variable. Positional values are refused
    because the message is variadic and would silently join the prompt.
    """
    for argument in extra_args:
        text = str(argument)
        if not text.startswith("-"):
            raise SafetyError(f"extra positional argument {text!r} would change the prompt")
        name = text.split("=", 1)[0]
        if name in RESERVED_RUN_ARGS:
            raise SafetyError(f"argument {name!r} is reserved for comparable runs")
        raise SafetyError(f"extra argument {name!r} is not permitted in a comparable run")


def validate_extra_env_names(names: Sequence[str]) -> None:
    """Refuse environment names that could redirect auth, config or service."""
    for name in names:
        if not isinstance(name, str) or not name:
            raise SafetyError("extra environment names must be non-empty strings")
        upper = name.upper()
        if upper in RESERVED_ENV_NAMES or upper.startswith(RESERVED_ENV_PREFIXES):
            raise SafetyError(f"environment variable {name!r} is reserved for isolated runs")
        if upper not in EXTRA_ENV_ALLOWLIST:
            raise SafetyError(
                f"environment variable {name!r} is not in the allowed extra set "
                f"{sorted(EXTRA_ENV_ALLOWLIST)}"
            )


def validate_model(model: str) -> dict[str, Any]:
    """The comparison model must be the exact historical model string."""
    if model != EXPECTED_MODEL:
        raise SafetyError(
            f"model must be exactly {EXPECTED_MODEL!r} for a comparable run, got {model!r}"
        )
    return {
        "model": model,
        "expected": EXPECTED_MODEL,
        "reasoning_variant": "max",
        "exact_match": True,
    }


def verify_file_hash(path: str | Path, expected_sha256: str, role: str) -> str:
    target = Path(path)
    if not target.is_file():
        raise SafetyError(f"{role} file does not exist: {target}")
    if not isinstance(expected_sha256, str) or not re.fullmatch(r"[0-9a-f]{64}", expected_sha256):
        raise SafetyError(f"{role}: expected sha256 must be 64 lowercase hex characters")
    actual = sha256_file(target)
    if actual != expected_sha256:
        raise SafetyError(f"{role} hash mismatch: expected {expected_sha256}, got {actual}")
    return actual


@dataclass(frozen=True)
class RunPaths:
    label: str
    root: Path
    home: Path
    config: Path
    data: Path
    state: Path
    cache: Path
    tmp: Path
    db: Path
    output: Path
    workspace: Path
    logs: Path

    def writable_targets(self) -> dict[str, Path]:
        return {key: getattr(self, key) for key in WRITABLE_TARGET_KEYS}

    def env_overrides(self) -> dict[str, str]:
        return {
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.config),
            "XDG_DATA_HOME": str(self.data),
            "XDG_STATE_HOME": str(self.state),
            "XDG_CACHE_HOME": str(self.cache),
            "TMPDIR": str(self.tmp),
        }

    def as_dict(self) -> dict[str, str]:
        return {key: str(value) for key, value in self.writable_targets().items()}


def build_run_paths(runs_root: str | Path, label: str) -> RunPaths:
    """Create the path layout for one run; refuse anything near production."""
    if not LABEL_RE.fullmatch(label):
        raise SafetyError(f"run label must match {LABEL_RE.pattern}: {label!r}")
    root_input = Path(runs_root)
    if not root_input.is_absolute():
        raise SafetyError("runs root must be an absolute path")
    root = (root_input / label).resolve()
    for name, production in production_dirs().items():
        production = production.resolve()
        if root == production or _is_within(root, production) or _is_within(production, root):
            raise SafetyError(f"run directory {root} overlaps production {name} directory {production}")
    home = root / "home"
    data = home / ".local" / "share"
    paths = RunPaths(
        label=label,
        root=root,
        home=home,
        config=home / ".config",
        data=data,
        state=home / ".local" / "state",
        cache=home / ".cache",
        tmp=root / "tmp",
        db=data / "rally" / "rally.db",
        output=root / "output",
        workspace=root / "workspace",
        logs=root / "logs",
    )
    assert_isolated(paths)
    return paths


def assert_isolated(paths: RunPaths) -> None:
    root = paths.root.resolve()
    if paths.home.resolve() == Path.home().resolve():
        raise SafetyError("run HOME must not be the real user HOME")
    production = production_dirs()
    for key, target in paths.writable_targets().items():
        resolved = target.resolve()
        if not _is_within(resolved, root):
            raise SafetyError(f"{key} path {resolved} is outside the run root {root}")
        for name, directory in production.items():
            directory = directory.resolve()
            if resolved == directory or _is_within(resolved, directory):
                raise SafetyError(f"{key} path {resolved} is inside production {name} directory {directory}")
    if not _is_within(paths.db.resolve(), paths.data.resolve()):
        raise SafetyError("run database must live under the run data directory")


def build_child_env(
    paths: RunPaths,
    base_env: Mapping[str, str],
    credential_env_names: Sequence[str] = (),
    extra_env_names: Sequence[str] = (),
) -> tuple[dict[str, str], list[str]]:
    """Build a minimal child environment.

    Only allowlisted names, explicitly requested names and explicitly named
    credential variables are copied. Everything else, including any other
    provider key in the parent environment, is dropped. Values are never
    written to disk or to logs by this module.
    """
    env: dict[str, str] = {}
    validate_extra_env_names(extra_env_names)
    for name in BASE_ENV_ALLOWLIST:
        if name in base_env:
            env[name] = base_env[name]
    for name in extra_env_names:
        if name in base_env:
            env[name] = base_env[name]
    missing_credentials: list[str] = []
    for name in credential_env_names:
        if base_env.get(name):
            env[name] = base_env[name]
        else:
            missing_credentials.append(name)
    env.update(paths.env_overrides())
    for name in env:
        if name.startswith(NEVER_INHERIT_PREFIXES) and name not in credential_env_names:
            raise SafetyError(f"refusing to inherit {name} without an explicit credential request")
    return env, missing_credentials


def rally_argv(
    binary: str | Path,
    prompt: str,
    agent_name: str,
    model: str,
    extra_args: Sequence[str] = (),
) -> list[str]:
    """The one-shot, private-server invocation. Never ``serve``."""
    validate_model(model)
    validate_extra_args(extra_args)
    if not isinstance(prompt, str) or not prompt.strip():
        raise SafetyError("prompt is empty")
    if not agent_name or "/" in agent_name or ".." in agent_name:
        raise SafetyError(f"invalid agent name {agent_name!r}")
    argv = [
        str(binary),
        "run",
        prompt,
        "--model",
        model,
        "--agent",
        agent_name,
        "--format",
        "json",
        "--standalone",
        *extra_args,
    ]
    if "serve" in argv:
        raise SafetyError("the harness must never start the production service")
    return argv


def prepare_agent_copy(
    agent_source: str | Path,
    expected_sha256: str,
    destination_config: str | Path,
    agent_name: str,
) -> dict[str, Any]:
    """Verify the untouched agent file, then place a byte-exact read-only copy.

    The source is only ever opened for reading. Its hash is verified again by
    the caller after the run.
    """
    source = Path(agent_source)
    verified = verify_file_hash(source, expected_sha256, "agent")
    if not agent_name or "/" in agent_name or ".." in agent_name:
        raise SafetyError(f"invalid agent name {agent_name!r}")
    destination = Path(destination_config) / "rally" / "agent" / f"{agent_name}.md"
    destination.parent.mkdir(parents=True, exist_ok=True)
    payload = source.read_bytes()
    destination.write_bytes(payload)
    destination.chmod(0o444)
    copied = sha256_file(destination)
    if copied != verified:
        raise SafetyError(f"agent copy hash mismatch: {copied} != {verified}")
    return {
        "source": str(source),
        "source_sha256": verified,
        "destination": str(destination),
        "destination_sha256": copied,
        "source_opened_for_write": False,
    }


def assert_source_vault(source_vault: str | Path, home: str | Path | None = None) -> Path:
    """A read-only credential/source directory, never rally's own directories."""
    vault = Path(source_vault).expanduser().resolve()
    if not vault.is_dir():
        raise SafetyError(f"source vault is not a directory: {vault}")
    production = production_dirs(home)
    for name, directory in production.items():
        directory = directory.resolve()
        if vault == directory or _is_within(vault, directory) or _is_within(directory, vault):
            raise SafetyError(
                f"source vault must not overlap rally's production {name} directory "
                f"{directory}; point it at a narrow credential directory outside rally's state"
            )
    if (vault / "rally.db").exists():
        raise SafetyError(
            f"source vault {vault} contains rally.db; refusing to expose the full user database"
        )
    return vault


def bwrap_argv(
    paths: RunPaths,
    inner_argv: Sequence[str],
    source_vault: str | Path | None = None,
    bwrap_bin: str | None = None,
    network: str = "shared",
) -> dict[str, Any]:
    """Build a bubblewrap command or refuse to run.

    Everything on the host is read-only. Only ``paths.root`` is writable, and
    every writable target is asserted to be inside it. The source vault, if
    given, is read-only by construction (it sits under the read-only root
    bind); it is never copied.

    The child environment is deliberately not embedded here: the caller
    passes the already-sanitised environment to the process, so credential
    values never appear in a command line or process argument list.
    """
    executable = bwrap_bin or shutil.which("bwrap")
    if not executable:
        raise SafetyError(
            "bubblewrap (bwrap) is required for an opt-in live run; refusing to run unsandboxed"
        )
    assert_isolated(paths)
    vault = assert_source_vault(source_vault) if source_vault else None
    if network not in NETWORK_MODES:
        raise SafetyError(f"network mode must be one of {NETWORK_MODES}, got {network!r}")
    argv: list[str] = [
        executable,
        "--die-with-parent",
        "--new-session",
        "--unshare-pid",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--bind",
        str(paths.root),
        str(paths.root),
        "--chdir",
        str(paths.workspace),
        "--",
    ]
    # Hide rally's own production directories inside the sandbox. The host root
    # bind above is already read-only; this also removes read access to the
    # user's database, credential store and config from the child.
    shadow_args: list[str] = []
    shadowed: list[str] = []
    for directory in production_dirs().values():
        resolved = directory.resolve()
        if str(resolved) in shadowed or not resolved.exists():
            continue
        shadow_args.extend(["--tmpfs", str(resolved)])
        shadowed.append(str(resolved))
    insert_at = argv.index("--dev")
    argv[insert_at:insert_at] = shadow_args
    if network == "isolated":
        argv.insert(argv.index("--"), "--unshare-net")
    # The run-local config (agent copy + provider template) is made read-only
    # inside the sandbox, so the writable run root cannot rewrite it mid-run.
    read_only_binds: list[str] = []
    config_dir = paths.config / "rally"
    if config_dir.exists():
        chdir_at = argv.index("--chdir")
        argv[chdir_at:chdir_at] = ["--ro-bind", str(config_dir), str(config_dir)]
        read_only_binds.append(str(config_dir))
    argv.extend(str(item) for item in inner_argv)
    writable = [str(paths.root)]
    for target in paths.writable_targets().values():
        if not any(_is_within(target.resolve(), Path(item).resolve()) for item in writable):
            raise SafetyError(f"writable target {target} is not covered by a writable bind")
    if vault is not None:
        for item in writable:
            item_path = Path(item).resolve()
            if _is_within(vault, item_path) or _is_within(item_path, vault):
                raise SafetyError(f"source vault {vault} overlaps writable path {item}")
    return {
        "argv": argv,
        "isolation": {
            "backend": "bubblewrap",
            "host_filesystem": "read-only",
            "writable_paths": writable,
            "read_only_binds": read_only_binds,
            "network": (
                "isolated (no egress)"
                if network == "isolated"
                else "shared (provider egress; local services reachable)"
            ),
            "home": str(paths.home),
            "xdg_config_home": str(paths.config),
            "xdg_data_home": str(paths.data),
            "xdg_state_home": str(paths.state),
            "xdg_cache_home": str(paths.cache),
            "database": str(paths.db),
            "tmpdir": str(paths.tmp),
            "source_vault": str(vault) if vault else UNKNOWN,
            "source_vault_access": "read-only via root read-only bind" if vault else "not mounted",
            "production_directories_shadowed": shadowed,
            "production_directories_access": "hidden by empty in-sandbox mounts",
            "production_service": "not used (rally run --standalone)",
            "credentials": "environment only, never written or logged",
        },
    }


def redact_output(text: str, env: Mapping[str, str], credential_env_names: Iterable[str]) -> str:
    """Redact credential values and URL userinfo before anything is logged."""
    secrets = [env.get(name, "") for name in credential_env_names]
    return redact(redact_url_credentials(text or ""), secrets)


def assert_no_secrets_in_argv(
    argv: Sequence[str],
    env: Mapping[str, str],
    credential_env_names: Iterable[str],
) -> None:
    """Fail closed if a credential value would reach a process argument list.

    The message names only the variable and the argv position; it never
    echoes the value or the argument.
    """
    for name in credential_env_names:
        value = env.get(name, "")
        if not value:
            continue
        for index, item in enumerate(argv):
            if value in str(item):
                raise SafetyError(
                    f"credential {name} would appear in argv position {index}; refusing to run"
                )


def validate_egress_probe(payload: Any) -> dict[str, Any]:
    """Check a no-model sandbox probe artifact before trusting shared networking.

    The harness can only read the artifact; it cannot re-run the probe without
    live execution, so verification remains external and is reported as such.
    """
    empty = {
        "verified": False,
        "reasons": [],
        "asserted_by_external_probe": False,
        "reverified_by_harness": False,
    }
    if payload is None:
        empty["reasons"] = ["no no-model sandbox probe result supplied"]
        return empty
    if not isinstance(payload, Mapping):
        empty["reasons"] = ["probe result must be a JSON object"]
        return empty
    reasons: list[str] = []
    if payload.get("backend") != "bubblewrap":
        reasons.append("backend must be 'bubblewrap'")
    if payload.get("network_egress") not in ("blocked", "provider_only"):
        reasons.append("network_egress must be 'blocked' or 'provider_only'")
    if payload.get("production_service_reachable") is not False:
        reasons.append("production_service_reachable must be explicitly false")
    if payload.get("writes_outside_run_root") is not False:
        reasons.append("writes_outside_run_root must be explicitly false")
    model_calls = payload.get("model_calls")
    if not isinstance(model_calls, int) or isinstance(model_calls, bool) or model_calls != 0:
        reasons.append("model_calls must be the integer 0")
    verified_at = payload.get("verified_at")
    if not isinstance(verified_at, str) or not verified_at.strip():
        reasons.append("verified_at must be a non-empty string")
    commands = payload.get("commands")
    if not isinstance(commands, list) or not commands:
        reasons.append("commands must be a non-empty list of the probe commands")
    return {
        "verified": not reasons,
        "reasons": reasons,
        "asserted_by_external_probe": True,
        "reverified_by_harness": False,
        "note": "the harness reads the artifact; it cannot re-run the probe",
    }


def require_verified_egress(isolation: Mapping[str, Any], probe: Any) -> dict[str, Any]:
    """Allow a run only with an isolated network or a verified no-model probe.

    Shared host networking reaches local services, so a read-only filesystem
    alone is not proof that the production service is untouched. This gate
    fails closed rather than weakening that requirement.
    """
    network = str(isolation.get("network", ""))
    if network.startswith("isolated"):
        return {"allowed": True, "reason": "network namespace is isolated (--unshare-net)"}
    result = validate_egress_probe(probe)
    if not result["verified"]:
        raise SafetyError(
            "live execution is disabled until a real no-model sandbox probe "
            "verifies egress isolation: " + "; ".join(result["reasons"])
        )
    return {
        "allowed": True,
        "reason": "supplied no-model probe artifact is complete",
        "probe": result,
    }
