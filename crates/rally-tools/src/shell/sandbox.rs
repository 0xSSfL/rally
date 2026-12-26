//! Bubblewrap jail for agent shell commands (phase 119 design, `features.sandbox`):
//! P1 filesystem/env jail, P2 allowlist proxy + denial cards, P3 settings/git/SSH
//! policy, P4 Landlock + seccomp second wall.
//!
//! On by default (`features.sandbox`, legacy `experimental.sandbox` still read; explicit
//! opt-out `features.sandbox: false`). When enabled, a command runs under
//! `bwrap --unshare-all` (user, mount, network,
//! pid, ipc, uts and cgroup namespaces): the only writable bind is the session workspace
//! (realpath; plus a linked worktree's gitdir), system directories are read-only, home and
//! every other worktree are simply not mounted, `/tmp` and the sandbox `HOME` are tmpfs, the
//! environment is allowlisted with secret-pattern scrubbing, and network exists only through
//! a per-plan host-side allowlist proxy (empty allowlist = everything denied instantly and
//! recorded as an approval card). Each plan is its own sandbox instance bound to its
//! workspace+session: parallel agents share no writable sandbox state and an approval for
//! one session/workspace never grants another; two agents deliberately pointed at the same
//! workspace do share that workspace, with the usual write-conflict risk.
//!
//! Fail-if-unavailable depends on how the sandbox was enabled ([`SandboxMode`]): an
//! explicit opt-in (`features.sandbox: true` or `RALLY_FLAGS=sandbox`) is fail-closed —
//! if `bwrap` is missing or the self-test jail fails, the command refuses rather than
//! run unsandboxed. The default-on mode jails where bubblewrap works and, where it is
//! unavailable (or off Linux), falls back to unsandboxed with a loud warning instead of
//! breaking every shell command on that machine. Network allowlist approvals are
//! unchanged in both modes. This is a blast-radius / cycle reducer, not a security
//! boundary against a
//! malicious owner or repo. The owner's own terminal (PTY tabs, `!` commands) is not sandboxed.
//!
//! Known limits, stated plainly: network only to owner-allowlisted hosts (package installs,
//! `git push`, API calls need an approval first); home toolchains and caches (`~/.cargo`,
//! `~/.local/bin`, …) are hidden, so a shell or tool installed only under home cannot run;
//! git gets identity env only (no global config, no credential helpers), and the SSH agent
//! only when the owner policy opts in. The in-jail wrapper needs `python3` under a mounted
//! system directory: without it, a network allowance refuses fail-closed, and with no network
//! policy the P1 jail still runs but without the proxy, Landlock or seccomp (stated in
//! [`availability_detail`]).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use super::sandbox_policy::{SandboxDenial, SandboxPolicy, denials, policy, resolve_denial, save_policy};
use super::sandbox_policy as policy_mod;
use super::sandbox_proxy;

/// The sandbox `HOME`: a tmpfs, never the owner's home.
pub const SANDBOX_HOME: &str = "/sandbox-home";
/// `RLIMIT_NPROC` for sandboxed commands (fork-bomb bound).
pub const LIMIT_NPROC: u64 = 512;
/// `RLIMIT_FSIZE` for sandboxed commands (disk-fill bound): 1 GiB.
pub const LIMIT_FSIZE: u64 = 1024 * 1024 * 1024;
/// `RLIMIT_NOFILE` for sandboxed commands.
pub const LIMIT_NOFILE: u64 = 4096;

const INSTALL_HINT: &str = "Install bubblewrap (Arch: `pacman -S bubblewrap`; Debian/Ubuntu: `apt install bubblewrap`) \
                            or opt out with `features.sandbox: false`. Refusing to run the command unsandboxed.";

/// How the sandbox was enabled for one invocation, which decides what happens where
/// bubblewrap is unavailable. Mirrors `rally_config::flag::SandboxMode` (this crate
/// cannot depend on rally-config); the host that resolved the flag carries the mode
/// on the invocation ([`crate::host::SandboxRequest`]) — it is never re-derived here
/// from env or config-file text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxMode {
    /// `features.sandbox: false` (or `-sandbox`): no jail, by explicit opt-out.
    Off,
    /// On by default: jail where bubblewrap works; loud unsandboxed fallback where not.
    #[default]
    DefaultOn,
    /// Explicitly opted in (`features.sandbox: true`, legacy `experimental.sandbox:
    /// true`, or `RALLY_FLAGS=sandbox`): fail-closed, never run unsandboxed.
    Explicit,
}

impl SandboxMode {
    /// Whether a jail should be attempted at all.
    pub fn enabled(self) -> bool {
        self != SandboxMode::Off
    }
}

/// The unavailable-bubblewrap decision: `Ok(())` = fall back unsandboxed (default-on,
/// with the loud warning the caller logs; off needs no fallback), `Err` = refuse
/// (explicit opt-in).
pub fn unavailable_decision(mode: SandboxMode, reason: &str) -> Result<(), String> {
    match mode {
        SandboxMode::Off | SandboxMode::DefaultOn => Ok(()),
        SandboxMode::Explicit => Err(reason.to_string()),
    }
}

/// Loud warning for the default-on fallback. Logged per command on purpose: running
/// unsandboxed must never be silent.
pub fn fallback_warning(reason: &str) -> String {
    format!(
        "WARNING: shell sandbox is on by default but bubblewrap is unavailable here, so this command runs UNSANDBOXED. {reason} Install bubblewrap to get the jail, set `features.sandbox: true` to refuse instead of falling back, or `features.sandbox: false` to opt out."
    )
}

/// How `/proc` is provided inside the jail. Mounting a fresh procfs is preferred; some nested
/// VMs deny it, where a read-only bind of the host `/proc` still works (phase 119 spike). The
/// self-test decides once and caches the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcMode {
    Mount,
    RoBind,
}

/// A probed, working bubblewrap on this machine.
#[derive(Debug, Clone)]
pub struct Probe {
    pub bwrap: PathBuf,
    pub version: String,
    pub proc: ProcMode,
    /// `prlimit` (util-linux), used to apply rlimits on the daemon path, which cannot `pre_exec`.
    /// When absent, daemon-run sandboxed commands run without rlimits (the jail itself is
    /// unchanged); the spawn path always applies them via `pre_exec`.
    pub prlimit: Option<PathBuf>,
    /// `python3` under a mounted system directory, for the in-jail wrapper
    /// (proxy bridge + Landlock/seccomp). `None` = no bridge/second wall.
    pub python3: Option<PathBuf>,
}

/// A command transformed to run inside the jail: spawn `program` with `args`, exactly `env`
/// (already scrubbed; also passed via `--setenv` after `--clearenv`), from `cwd` on the host.
#[derive(Debug, Clone)]
pub struct SandboxPlan {
    pub program: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub cwd: String,
    /// Whether rlimits are already wrapped into `program`/`args` (daemon + `prlimit`). When
    /// false on the spawn path the caller must call [`apply_rlimits`]; when false on the daemon
    /// path `prlimit` was unavailable and the command runs without rlimits (documented above).
    pub rlimits_wrapped: bool,
}

/// Whether an environment name looks like a credential, whatever the allowlist says. Checked
/// before the allowlist, so e.g. `OPENCODE_API_KEY` never passes through the `OPENCODE*` rule.
pub fn is_secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.ends_with("_KEY")
        || upper == "KEY"
        || upper.contains("_TOKEN")
        || upper.contains("SECRET")
        || upper.contains("PASSWORD")
        || upper.contains("PASSWD")
        || upper.contains("CREDENTIAL")
        || upper.starts_with("AWS_")
        || upper.starts_with("OPENAI_")
        || upper.starts_with("ANTHROPIC_")
        || upper == "SSH_AUTH_SOCK"
        || upper == "DBUS_SESSION_BUS_ADDRESS"
        || upper == "XDG_RUNTIME_DIR"
        || upper == "DISPLAY"
        || upper == "WAYLAND_DISPLAY"
        || upper == "GNUPGHOME"
}

/// The P1 environment allowlist: `PATH`, `TERM`, `LANG`/`LC_*`, `TZ`, `USER`, and the rally
/// markers (`AGENT`, `OPENCODE*`, `AI_AGENT`). Everything else — notably the owner's full
/// inherited environment with its API keys — is dropped.
fn is_allowlisted(name: &str) -> bool {
    matches!(name, "PATH" | "TERM" | "LANG" | "TZ" | "USER" | "AGENT" | "AI_AGENT")
        || name.starts_with("LC_")
        || name == "OPENCODE"
        || name.starts_with("OPENCODE_")
}

/// Scrub an invocation environment for the jail: allowlist minus secret patterns, with `HOME`
/// and `TMPDIR` pointed at the sandbox tmpfs mounts. Sorted, so the `--setenv` args are stable.
pub fn scrub_env(env: &HashMap<String, String>) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = env
        .iter()
        .filter(|(name, _)| is_allowlisted(name) && !is_secret_name(name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    out.entry("PATH".to_string()).or_insert_with(|| "/usr/local/bin:/usr/bin:/bin".to_string());
    if out.get("PATH").is_some_and(|p| p.is_empty()) {
        out.insert("PATH".to_string(), "/usr/local/bin:/usr/bin:/bin".to_string());
    }
    out.insert("HOME".to_string(), SANDBOX_HOME.to_string());
    // zsh reads $ZDOTDIR/.zshenv before $HOME; point it at the sandbox
    // home so a host ZDOTDIR (hidden inside the jail) can never break
    // shell startup or leak host config into the sandbox.
    out.insert("ZDOTDIR".to_string(), SANDBOX_HOME.to_string());
    out.insert("TMPDIR".to_string(), "/tmp".to_string());
    out
}

/// The bwrap argument vector (without the program name) for one jail. Pure: every filesystem
/// fact it needs is a parameter, so the jail shape is unit-testable without bubblewrap.
pub fn build_args(
    workspace: &Path,
    cwd: &Path,
    env: &BTreeMap<String, String>,
    proc: ProcMode,
    git_hooks: bool,
    etc_overlays: &[&str],
) -> Vec<String> {
    build_args_ext(workspace, cwd, env, proc, git_hooks, etc_overlays, &[], false)
}

/// [`build_args`] plus extra binds `(source, destination, read_only)` applied
/// after the workspace bind and before the root remount: settings/git
/// overlays, a linked worktree's gitdir, the proxy socket directory, the
/// opt-in SSH agent socket.
pub fn build_args_ext(
    workspace: &Path,
    cwd: &Path,
    env: &BTreeMap<String, String>,
    proc: ProcMode,
    git_hooks: bool,
    etc_overlays: &[&str],
    extra_binds: &[(String, String, bool)],
    cap_net_admin: bool,
) -> Vec<String> {
    let mut args: Vec<String> = [
        // No network, no host pid/ipc/uts/cgroup view, dies with rally, own session (no tty
        // injection back into the owner's terminal), empty environment to start from.
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
    ]
    .map(String::from)
    .to_vec();
    if cap_net_admin {
        // Only so the wrapper can bring loopback up in the fresh netns for
        // the proxy bridge; the wrapper drops all capabilities before
        // forking the shell. Never granted on the no-wrapper path.
        args.extend(["--cap-add".into(), "CAP_NET_ADMIN".into()]);
    }
    // System directories read-only. `-try` so a missing /lib64 (or a merged-/usr layout) is not
    // fatal. Home is deliberately absent: not mounted means hidden, credentials included.
    for dir in ["/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc"] {
        args.extend(["--ro-bind-try".into(), dir.into(), dir.into()]);
    }
    // Minimal /dev (null, zero, full, random, urandom, tty, pts, shm, fd, stdio links).
    args.extend(["--dev".into(), "/dev".into()]);
    // Credential files under the read-only /etc bind stay hidden even where permissions inside
    // the user namespace might otherwise expose them. Only files that exist on the host are
    // overlaid: bwrap cannot create the target inside the read-only /etc bind, so naming a
    // missing file (no sudoers on a sudo-less system) would fail every command.
    for file in etc_overlays {
        args.extend(["--ro-bind-try".into(), "/dev/null".into(), (*file).into()]);
    }
    match proc {
        ProcMode::Mount => args.extend(["--proc".into(), "/proc".into()]),
        ProcMode::RoBind => args.extend(["--ro-bind-try".into(), "/proc".into(), "/proc".into()]),
    }
    // Writable scratch that vanishes with the command, and a writable sandbox HOME.
    args.extend(["--tmpfs".into(), "/tmp".into()]);
    args.extend(["--tmpfs".into(), SANDBOX_HOME.into()]);
    // The one writable bind: this workspace/worktree at its real path. Other worktrees, the
    // vault and the rest of home are not mounted, so symlinks pointing at them dangle.
    let workspace = workspace.to_string_lossy().into_owned();
    args.extend(["--bind".into(), workspace.clone(), workspace.clone()]);
    if git_hooks {
        // Sandboxed code must not plant a hook the owner's next host-side git run would execute.
        let hooks = format!("{workspace}/.git/hooks");
        args.extend(["--ro-bind".into(), hooks.clone(), hooks]);
    }
    for (source, destination, read_only) in extra_binds {
        let flag = if *read_only { "--ro-bind" } else { "--bind" };
        args.extend([flag.into(), source.clone(), destination.clone()]);
    }
    // The parent chain bwrap created for the workspace bind lives on the root tmpfs; remount
    // it read-only so `../escape` fails instead of landing in a writable ephemeral parent.
    // Submounts (workspace, /tmp, sandbox HOME) stay writable.
    args.extend(["--remount-ro".into(), "/".into()]);
    args.extend(["--chdir".into(), cwd.to_string_lossy().into_owned()]);
    for (name, value) in env {
        args.extend(["--setenv".into(), name.clone(), value.clone()]);
    }
    args.push("--".into());
    args
}

/// The credential files under `/etc` that exist on this host and get hidden in the jail.
fn etc_overlays() -> Vec<&'static str> {
    ["/etc/shadow", "/etc/gshadow", "/etc/sudoers"].into_iter().filter(|file| Path::new(file).exists()).collect()
}

static PROBE: OnceLock<Result<Probe, String>> = OnceLock::new();

/// The cached bubblewrap self-test: find `bwrap`, read its version, and run a minimal jail
/// (`true` inside) once per process, trying a proc mount before the read-only bind fallback.
/// The first real command is never the probe.
pub fn availability() -> Result<&'static Probe, String> {
    PROBE.get_or_init(probe).as_ref().map_err(|e| e.clone())
}

/// `(available, detail)` for the settings endpoint: the version and proc mode when the jail
/// works, otherwise the honest reason (with the install hint).
pub fn availability_detail() -> (bool, String) {
    match availability() {
        Ok(probe) => {
            let proc = match probe.proc {
                ProcMode::Mount => "proc mount",
                ProcMode::RoBind => "proc read-only bind (mount denied here)",
            };
            let limits = if probe.prlimit.is_some() { "prlimit available" } else { "prlimit missing: daemon commands run without rlimits" };
            let bridge = if probe.python3.is_some() {
                "python3 wrapper available (allowlist proxy bridge)"
            } else {
                "python3 missing: proxy bridge/landlock/seccomp unavailable, network allowances will refuse"
            };
            let landlock = if landlock_available() {
                format!("landlock available (ABI {})", landlock_abi())
            } else {
                "landlock unavailable (bubblewrap-only)".to_string()
            };
            (true, format!("{}; {proc}; {limits}; {bridge}; {landlock}", probe.version))
        }
        Err(reason) => (false, reason),
    }
}

/// `python3` resolved under a directory the jail mounts; a home-only python
/// is invisible inside, so it does not count.
fn python3_path() -> Option<PathBuf> {
    let found = crate::util::which("python3", None)?;
    let real = std::fs::canonicalize(&found).unwrap_or(found);
    ["/usr", "/lib", "/lib64", "/bin", "/sbin"].iter().any(|dir| real.starts_with(dir)).then_some(real)
}

static LANDLOCK_ABI: OnceLock<i64> = OnceLock::new();

/// Landlock ABI version from `landlock_create_ruleset(NULL, 0, VERSION)`, or
/// -1 when the kernel/LSM does not offer it.
fn landlock_abi() -> i64 {
    *LANDLOCK_ABI.get_or_init(|| {
        #[cfg(target_os = "linux")]
        {
            // 444 on both x86_64 and aarch64 (asm-generic numbering).
            let abi = unsafe { libc::syscall(444, std::ptr::null::<libc::c_void>(), 0usize, 1u32) };
            if abi < 0 { -1 } else { abi as i64 }
        }
        #[cfg(not(target_os = "linux"))]
        {
            -1
        }
    })
}

/// Whether the Landlock second wall can be applied inside the jail. When
/// false the jail is bubblewrap-only (never fail-open beyond P1).
pub fn landlock_available() -> bool {
    landlock_abi() >= 1
}

fn probe() -> Result<Probe, String> {
    if !cfg!(target_os = "linux") {
        return Err(format!(
            "sandbox is enabled but only supported on Linux (bubblewrap); this build runs on {}. \
             Opt out with `features.sandbox: false`. Refusing to run the command unsandboxed.",
            std::env::consts::OS
        ));
    }
    let Some(bwrap) = crate::util::which("bwrap", None) else {
        return Err(format!("sandbox is enabled but bubblewrap (`bwrap`) was not found on PATH. {INSTALL_HINT}"));
    };
    let version = std::process::Command::new(&bwrap)
        .arg("--version")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "bubblewrap (version unknown)".to_string());
    let mut last_error = String::new();
    for proc in [ProcMode::Mount, ProcMode::RoBind] {
        match self_test(&bwrap, proc) {
            Ok(()) => {
                return Ok(Probe {
                    bwrap,
                    version,
                    proc,
                    prlimit: crate::util::which("prlimit", None),
                    python3: python3_path(),
                });
            }
            Err(error) => last_error = error,
        }
    }
    Err(format!(
        "sandbox is enabled but the bubblewrap self-test jail failed ({last_error}). \
         Unprivileged user namespaces may be disabled on this kernel. {INSTALL_HINT}"
    ))
}

/// One minimal jail running `true`, with a hard timeout so a wedged namespace setup cannot hang
/// the first command.
fn self_test(bwrap: &Path, proc: ProcMode) -> Result<(), String> {
    let true_bin = ["/bin/true", "/usr/bin/true"].into_iter().find(|p| Path::new(p).exists()).unwrap_or("/bin/true");
    let env = BTreeMap::new();
    let mut args = build_args(Path::new("/"), Path::new("/"), &env, proc, false, &etc_overlays());
    // The self-test binds no workspace: drop the `--bind / /` pair build_args added for it.
    if let Some(at) = args.iter().position(|a| a == "--bind") {
        args.drain(at..at + 3);
    }
    args.push(true_bin.to_string());
    let mut child = std::process::Command::new(bwrap)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start bwrap: {e}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    use std::io::Read;
                    let _ = pipe.read_to_string(&mut stderr);
                }
                let stderr = stderr.trim();
                return Err(if stderr.is_empty() {
                    format!("bwrap exited with {status}")
                } else {
                    format!("bwrap exited with {status}: {stderr}")
                });
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("bwrap self-test timed out after 5s".to_string());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(e) => return Err(format!("bwrap self-test failed: {e}")),
        }
    }
}

/// Extra binds + bookkeeping computed from the workspace shape (P3).
struct Overlays {
    binds: Vec<(String, String, bool)>,
    /// Empty settings mountpoints bwrap creates on the host; the proxy thread
    /// removes them again (while still empty) when the command ends.
    cleanup_files: Vec<PathBuf>,
    /// Writable paths beyond the workspace for Landlock (linked gitdirs).
    landlock_rw: Vec<String>,
    git_hooks: bool,
}

/// Settings files that grant execution must not be plantable from inside the
/// jail (CVE-2026-25725 shape): an existing `settings.json` is bound
/// read-only over itself; an absent one in an existing config dir gets
/// `/dev/null` bound over it so it cannot be created. Same for `.git/config`
/// and `.git/hooks`. A linked worktree's gitdir (and its commondir) is bound
/// writable — git needs index/locks — with config/hooks read-only overlays.
fn overlays(workspace: &Path) -> Overlays {
    let mut out = Overlays { binds: Vec::new(), cleanup_files: Vec::new(), landlock_rw: Vec::new(), git_hooks: false };
    let ro = |out: &mut Overlays, source: &Path, destination: &Path| {
        out.binds.push((source.to_string_lossy().into_owned(), destination.to_string_lossy().into_owned(), true));
    };
    for dir_name in [".rally", ".claude", ".opencode"] {
        let dir = workspace.join(dir_name);
        if dir.is_dir() {
            let settings = dir.join("settings.json");
            if settings.is_file() {
                ro(&mut out, &settings, &settings);
            } else if !settings.exists() {
                ro(&mut out, Path::new("/dev/null"), &settings);
                out.cleanup_files.push(settings);
            }
        }
    }
    let git = workspace.join(".git");
    if git.is_dir() {
        let config = git.join("config");
        if config.is_file() {
            ro(&mut out, &config, &config);
        }
        out.git_hooks = git.join("hooks").is_dir();
    } else if git.is_file() {
        // Linked worktree: `.git` is a file `gitdir: <main>/.git/worktrees/<name>`.
        if let Some(gitdir) = linked_gitdir(&git) {
            let commondir = std::fs::read_to_string(gitdir.join("commondir"))
                .ok()
                .map(|text| resolve_relative(&gitdir, text.trim()))
                .and_then(|path| std::fs::canonicalize(path).ok())
                .filter(|path| path != &gitdir && safe_gitdir(path));
            for dir in std::iter::once(&gitdir).chain(commondir.iter()) {
                out.binds.push((dir.to_string_lossy().into_owned(), dir.to_string_lossy().into_owned(), false));
                out.landlock_rw.push(dir.to_string_lossy().into_owned());
            }
            // Config/hooks live in the commondir for linked worktrees.
            let config_home = commondir.as_deref().unwrap_or(&gitdir);
            let config = config_home.join("config");
            if config.is_file() {
                ro(&mut out, &config, &config);
            }
            let hooks = config_home.join("hooks");
            if hooks.is_dir() {
                ro(&mut out, &hooks, &hooks);
            }
            let worktree_config = gitdir.join("config.worktree");
            if worktree_config.is_file() {
                ro(&mut out, &worktree_config, &worktree_config);
            }
        } else {
            tracing::warn!(workspace = %workspace.display(), "sandbox: linked-worktree gitdir not bound (unparseable or unsafe); git may fail inside the jail");
        }
    }
    out
}

fn resolve_relative(base: &Path, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() { path.to_path_buf() } else { base.join(path) }
}

/// A gitdir we are willing to bind writable: a real git directory (HEAD plus
/// commondir/objects), never `/`, never home or an ancestor of home — a
/// repo-controlled `.git` file must not turn the jail bind into a home bind.
fn safe_gitdir(path: &Path) -> bool {
    if path == Path::new("/") || !path.join("HEAD").is_file() {
        return false;
    }
    if !path.join("commondir").is_file() && !path.join("objects").is_dir() {
        return false;
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).and_then(|h| std::fs::canonicalize(h).ok())
        && (path == home || home.starts_with(path))
    {
        return false;
    }
    true
}

fn linked_gitdir(git_file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(git_file).ok()?;
    let target = text.lines().find_map(|line| line.trim().strip_prefix("gitdir:"))?.trim();
    let workspace = git_file.parent()?;
    let real = std::fs::canonicalize(resolve_relative(workspace, target)).ok()?;
    safe_gitdir(&real).then_some(real)
}

static PLAN_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A fresh per-plan socket directory (mode 0700) under the temp dir. Unique
/// per plan, so parallel agents never share proxy/socket state. Kept short:
/// Unix socket paths cap at ~108 bytes.
fn socket_dir() -> Result<PathBuf, String> {
    let n = PLAN_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let name = format!("rally-sandbox-{}-{n}", std::process::id());
    let mut dir = std::env::temp_dir().join(&name);
    if dir.to_string_lossy().len() > 80 {
        dir = PathBuf::from("/tmp").join(&name);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("sandbox socket dir {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

/// Transform one invocation into its sandboxed form, or refuse honestly. `daemon` selects the
/// rlimit mechanism: the daemon path cannot `pre_exec`, so it wraps with `prlimit` when present
/// (and documents the gap when not); the spawn path leaves rlimits to [`apply_rlimits`].
/// The plan shape (program/args/env/cwd) is identical for both paths.
pub fn plan(
    workspace: &str,
    cwd: &str,
    shell: &str,
    command: &str,
    shell_args: &[String],
    env: &HashMap<String, String>,
    daemon: bool,
) -> Result<SandboxPlan, String> {
    plan_inner(workspace, cwd, shell, command, shell_args, env, daemon, None, None)
}

/// [`plan`] with the default-on fallback: `Ok(None)` means bubblewrap is unavailable
/// and the sandbox was only on by default, so the caller runs the command unsandboxed
/// (a loud warning is logged here), or the mode is [`SandboxMode::Off`]. An explicit
/// opt-in still refuses (`Err`), and so does every other plan error (cwd outside the
/// workspace, unmounted shell, …) in both enabled modes. `mode` is the flag state the
/// host resolved for this invocation; it is never re-derived from config text here.
pub fn plan_with_mode(
    workspace: &str,
    cwd: &str,
    shell: &str,
    command: &str,
    shell_args: &[String],
    env: &HashMap<String, String>,
    daemon: bool,
    mode: SandboxMode,
) -> Result<Option<SandboxPlan>, String> {
    if mode == SandboxMode::Off {
        return Ok(None);
    }
    if let Err(reason) = availability() {
        unavailable_decision(mode, &reason)?;
        tracing::warn!("{}", fallback_warning(&reason));
        return Ok(None);
    }
    plan_inner(workspace, cwd, shell, command, shell_args, env, daemon, None, None).map(Some)
}

/// `policy_override` replaces the owner policy file (tests); repo tightening
/// and this workspace/session's allow-once approvals still apply on top.
pub(crate) fn plan_inner(
    workspace: &str,
    cwd: &str,
    shell: &str,
    // The bare invocation command (no shell flags): stored on denials so
    // Allow-once+retry re-runs exactly this, for bash `-c` and zsh
    // `+o nomatch -c` alike.
    bare_command: &str,
    shell_args: &[String],
    env: &HashMap<String, String>,
    daemon: bool,
    policy_override: Option<SandboxPolicy>,
    // `None` = read the host process proxy env; `Some(None)` = force direct;
    // `Some(Some(..))` = injected upstream proxies (tests).
    upstream_override: Option<Option<sandbox_proxy::UpstreamProxies>>,
) -> Result<SandboxPlan, String> {
    let probe = availability()?;
    let workspace_real = std::fs::canonicalize(workspace)
        .map_err(|e| format!("sandbox is enabled but the workspace {workspace} cannot be resolved ({e}); refusing to run unsandboxed."))?;
    if workspace_real == Path::new("/") {
        return Err("sandbox is enabled but the workspace is `/`, which would jail nothing; refusing to run unsandboxed.".to_string());
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).and_then(|h| std::fs::canonicalize(h).ok())
        && (workspace_real == home || home.starts_with(&workspace_real))
    {
        return Err(format!(
            "sandbox is enabled but the workspace {} is your home directory or contains it, so the jail would expose \
             your credentials; open a project directory inside home instead. Refusing to run unsandboxed.",
            workspace_real.display()
        ));
    }
    let cwd_real = std::fs::canonicalize(cwd)
        .map_err(|e| format!("sandbox is enabled but the working directory {cwd} cannot be resolved ({e}); refusing to run unsandboxed."))?;
    if !cwd_real.starts_with(&workspace_real) {
        return Err(format!(
            "sandbox is enabled and the working directory {} is outside the workspace {}; the jail only mounts the \
             workspace, so the command was not run. Work inside the workspace or opt out with `features.sandbox: false`.",
            cwd_real.display(),
            workspace_real.display()
        ));
    }
    // A shell installed only under home (or /opt) is not mounted in the jail; say so instead of
    // failing with a bare exec error inside bwrap.
    if Path::new(shell).is_absolute() {
        let shell_real = std::fs::canonicalize(shell).unwrap_or_else(|_| PathBuf::from(shell));
        let mounted = ["/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc"]
            .iter()
            .any(|dir| shell_real.starts_with(dir))
            || shell_real.starts_with(&workspace_real);
        if !mounted {
            return Err(format!(
                "sandbox is enabled but the configured shell {shell} is outside the directories the jail mounts \
                 (/usr, /bin, …); choose a system shell or opt out with `features.sandbox: false`. Refusing to run unsandboxed."
            ));
        }
    }

    // Effective policy: owner file (or override), repo may only tighten, and
    // allow-once approvals scoped to exactly this workspace+session. A parent
    // agent has no engine path to widen a child's policy beyond this.
    let session_id = env.get("OPENCODE_SESSION_ID").cloned().filter(|s| !s.is_empty());
    let mut effective = policy_override.unwrap_or_else(policy_mod::policy);
    policy_mod::apply_repo_tighten(&mut effective, &workspace_real);
    for host in policy_mod::session_allows(&workspace_real.to_string_lossy(), session_id.as_deref()) {
        if !effective.allowed_domains.contains(&host) {
            effective.allowed_domains.push(host);
        }
    }
    let network_allowance = !effective.allowed_domains.is_empty() || !effective.allow_local_ports.is_empty();
    if probe.python3.is_none() && network_allowance {
        return Err(
            "sandbox is enabled with a network allowlist, but `python3` was not found under a system directory \
             (/usr, /bin, …), so the in-jail proxy bridge cannot run. Install python3 or clear the sandbox \
             network policy. Refusing to run the command unsandboxed or silently without its network."
                .to_string(),
        );
    }

    let mut overlays = overlays(&workspace_real);
    let mut scrubbed = scrub_env(env);

    // Git identity only (name/email from ~/.gitconfig), never the config file
    // itself, credential helpers or includes. Terminal prompts off: a jail
    // command must fail fast, not hang waiting for a password.
    scrubbed.insert("GIT_TERMINAL_PROMPT".to_string(), "0".to_string());
    // Inside the user namespace the workspace owner uid differs, so git's
    // dubious-ownership check would refuse the owner's own repo. The jail
    // only mounts this workspace (+ its gitdir), so trusting it is scoped.
    scrubbed.insert("GIT_CONFIG_COUNT".to_string(), "1".to_string());
    scrubbed.insert("GIT_CONFIG_KEY_0".to_string(), "safe.directory".to_string());
    scrubbed.insert("GIT_CONFIG_VALUE_0".to_string(), "*".to_string());
    let host_home = env.get("HOME").cloned().or_else(|| std::env::var("HOME").ok());
    if let Some(home) = host_home {
        if let Ok(text) = std::fs::read_to_string(Path::new(&home).join(".gitconfig")) {
            let (name, email) = policy_mod::parse_git_identity(&text);
            if let Some(name) = &name {
                scrubbed.insert("GIT_AUTHOR_NAME".to_string(), name.clone());
                scrubbed.insert("GIT_COMMITTER_NAME".to_string(), name.clone());
            }
            if let Some(email) = &email {
                scrubbed.insert("GIT_AUTHOR_EMAIL".to_string(), email.clone());
                scrubbed.insert("GIT_COMMITTER_EMAIL".to_string(), email.clone());
            }
        }
    }

    // SSH agent: only on explicit owner opt-in and only the socket itself.
    // The bind is deferred until after the socket-directory bind below,
    // which would otherwise mount over and hide the agent socket.
    let mut ssh_bind: Option<(String, String, bool)> = None;
    if effective.allow_ssh_agent {
        let sock = env.get("SSH_AUTH_SOCK").cloned().or_else(|| std::env::var("SSH_AUTH_SOCK").ok());
        if let Some(sock) = sock.filter(|s| !s.is_empty()) {
            let is_socket = std::fs::metadata(&sock)
                .map(|m| {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::FileTypeExt;
                        m.file_type().is_socket()
                    }
                    #[cfg(not(unix))]
                    {
                        false
                    }
                })
                .unwrap_or(false);
            if is_socket {
                let jail_sock = format!("{}/ssh-agent.sock", sandbox_proxy::JAIL_SOCKET_DIR);
                ssh_bind = Some((sock, jail_sock.clone(), true));
                scrubbed.insert("SSH_AUTH_SOCK".to_string(), jail_sock);
            }
        }
    }

    // Command argv inside the jail: wrapper (proxy bridge + Landlock/seccomp)
    // when python3 exists, else the bare shell on the P1 no-network path.
    let mut command: Vec<String> = Vec::new();
    if let Some(python3) = &probe.python3 {
        let dir = socket_dir()?;
        let start = (|| -> Result<(), String> {
            std::fs::write(dir.join("wrapper.py"), sandbox_proxy::WRAPPER_PY)
                .map_err(|e| format!("sandbox wrapper script: {e}"))?;
            if ssh_bind.is_some() {
                // Mountpoint for the agent socket inside the read-only
                // socket-dir bind; bwrap cannot create it there itself.
                std::fs::write(dir.join("ssh-agent.sock"), b"").map_err(|e| format!("sandbox ssh mountpoint: {e}"))?;
            }
            sandbox_proxy::start(
                dir.clone(),
                sandbox_proxy::ProxyContext {
                    policy: effective.clone(),
                    command: bare_command.to_string(),
                    cwd: cwd_real.to_string_lossy().into_owned(),
                    workspace: workspace_real.to_string_lossy().into_owned(),
                    session_id: session_id.clone(),
                    upstream: upstream_override.unwrap_or_else(|| Some(sandbox_proxy::UpstreamProxies::from_host_env())),
                    cleanup_files: overlays.cleanup_files.clone(),
                },
            )
        })();
        if let Err(error) = start {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("sandbox is enabled but its network proxy could not start ({error}); refusing to run unsandboxed."));
        }
        overlays.binds.push((
            dir.to_string_lossy().into_owned(),
            sandbox_proxy::JAIL_SOCKET_DIR.to_string(),
            true,
        ));
        let proxy = format!("http://127.0.0.1:{}", sandbox_proxy::BRIDGE_PORT);
        let socks = format!("socks5h://127.0.0.1:{}", sandbox_proxy::BRIDGE_PORT);
        for (name, value) in [
            ("http_proxy", &proxy),
            ("https_proxy", &proxy),
            ("HTTP_PROXY", &proxy),
            ("HTTPS_PROXY", &proxy),
            ("ALL_PROXY", &socks),
            ("all_proxy", &socks),
        ] {
            scrubbed.insert(name.to_string(), value.clone());
        }
        // Empty NO_PROXY: even localhost goes through the proxy, where it is
        // denied unless the owner declared the local port.
        scrubbed.insert("NO_PROXY".to_string(), String::new());
        scrubbed.insert("no_proxy".to_string(), String::new());
        let mut rw = vec![workspace_real.to_string_lossy().into_owned()];
        rw.extend(overlays.landlock_rw.iter().cloned());
        let config = serde_json::json!({ "rw": rw, "landlock": landlock_available() }).to_string();
        command.push(python3.to_string_lossy().into_owned());
        command.push(format!("{}/wrapper.py", sandbox_proxy::JAIL_SOCKET_DIR));
        command.push(config);
        command.push("--".to_string());
    }
    if let Some(bind) = ssh_bind {
        overlays.binds.push(bind);
    }
    command.push(shell.to_string());
    command.extend(shell_args.iter().cloned());

    let mut args = build_args_ext(
        &workspace_real,
        &cwd_real,
        &scrubbed,
        probe.proc,
        overlays.git_hooks,
        &etc_overlays(),
        &overlays.binds,
        probe.python3.is_some(),
    );
    args.extend(command);
    let env: HashMap<String, String> = scrubbed.into_iter().collect();
    let cwd = cwd_real.to_string_lossy().into_owned();
    if daemon && let Some(prlimit) = &probe.prlimit {
        // The daemon spawns the program itself, so rlimits ride in as a prlimit wrapper around
        // bwrap. Without prlimit this branch is skipped and daemon commands run without rlimits
        // (the jail is unaffected) — see Probe::prlimit.
        let mut wrapped = vec![
            format!("--nproc={LIMIT_NPROC}"),
            format!("--fsize={LIMIT_FSIZE}"),
            format!("--nofile={LIMIT_NOFILE}"),
            "--".to_string(),
            probe.bwrap.to_string_lossy().into_owned(),
        ];
        wrapped.extend(args);
        return Ok(SandboxPlan {
            program: prlimit.to_string_lossy().into_owned(),
            args: wrapped,
            env,
            cwd,
            rlimits_wrapped: true,
        });
    }
    Ok(SandboxPlan { program: probe.bwrap.to_string_lossy().into_owned(), args, env, cwd, rlimits_wrapped: false })
}

/// Apply the P1 rlimits to a spawn-path command via `pre_exec` (soft limits, clamped to the
/// current hard limits so a lower hard limit never makes the spawn itself fail).
#[cfg(unix)]
pub fn apply_rlimits(command: &mut tokio::process::Command) {
    // SAFETY: the closure only calls getrlimit/setrlimit, which are async-signal-safe, and
    // captures nothing.
    unsafe {
        command.pre_exec(|| {
            for (resource, limit) in [
                (libc::RLIMIT_NPROC, LIMIT_NPROC),
                (libc::RLIMIT_FSIZE, LIMIT_FSIZE),
                (libc::RLIMIT_NOFILE, LIMIT_NOFILE),
            ] {
                let mut current = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                if libc::getrlimit(resource, &mut current) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let soft = limit.min(current.rlim_max);
                if soft < current.rlim_cur {
                    let next = libc::rlimit { rlim_cur: soft, rlim_max: current.rlim_max };
                    if libc::setrlimit(resource, &next) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
pub fn apply_rlimits(_command: &mut tokio::process::Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn env_scrub_allowlists_and_drops_secrets() {
        let scrubbed = scrub_env(&env(&[
            ("PATH", "/usr/bin:/bin"),
            ("TERM", "xterm-256color"),
            ("LANG", "en_US.UTF-8"),
            ("LC_TIME", "fr_FR.UTF-8"),
            ("TZ", "Europe/Paris"),
            ("USER", "user"),
            ("AGENT", "1"),
            ("OPENCODE", "1"),
            ("OPENCODE_SESSION_ID", "ses_1"),
            ("OPENCODE_TERMINAL", "1"),
            ("AI_AGENT", "opencode"),
            // Secrets and desktop/session handles never pass, allowlist prefixes included.
            ("OPENAI_API_KEY", "sk-x"),
            ("ANTHROPIC_API_KEY", "sk-y"),
            ("AWS_SECRET_ACCESS_KEY", "z"),
            ("AWS_PROFILE", "prod"),
            ("MY_TOKEN", "t"),
            ("DB_PASSWORD", "p"),
            ("APP_SECRET", "s"),
            ("OPENCODE_API_KEY", "k"),
            ("SSH_AUTH_SOCK", "/run/user/1000/ssh.sock"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("DISPLAY", ":0"),
            ("HOME", "/home/user"),
            ("ZDOTDIR", "/home/user/.config/zsh"),
            ("CARGO_HOME", "/home/user/.cargo"),
            ("RANDOM_THING", "1"),
        ]));
        for kept in ["PATH", "TERM", "LANG", "LC_TIME", "TZ", "USER", "AGENT", "OPENCODE", "OPENCODE_SESSION_ID", "OPENCODE_TERMINAL", "AI_AGENT"] {
            assert!(scrubbed.contains_key(kept), "{kept} should be kept: {scrubbed:?}");
        }
        for dropped in [
            "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "AWS_SECRET_ACCESS_KEY", "AWS_PROFILE", "MY_TOKEN", "DB_PASSWORD",
            "APP_SECRET", "OPENCODE_API_KEY", "SSH_AUTH_SOCK", "DBUS_SESSION_BUS_ADDRESS", "DISPLAY", "CARGO_HOME",
            "RANDOM_THING",
        ] {
            assert!(!scrubbed.contains_key(dropped), "{dropped} must be scrubbed: {scrubbed:?}");
        }
        assert_eq!(scrubbed["HOME"], SANDBOX_HOME);
        assert_eq!(scrubbed["ZDOTDIR"], SANDBOX_HOME);
        assert_eq!(scrubbed["TMPDIR"], "/tmp");
    }

    #[test]
    fn arg_builder_shapes_the_jail() {
        let env = scrub_env(&env(&[("PATH", "/usr/bin:/bin"), ("TERM", "xterm")]));
        let args = build_args(Path::new("/home/u/project"), Path::new("/home/u/project/sub"), &env, ProcMode::RoBind, true, &["/etc/shadow"]);
        let joined = args.join(" ");
        for expected in [
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--ro-bind-try /usr /usr",
            "--ro-bind-try /etc /etc",
            "--dev /dev",
            "--ro-bind-try /dev/null /etc/shadow",
            "--ro-bind-try /proc /proc",
            "--tmpfs /tmp",
            "--tmpfs /sandbox-home",
            "--bind /home/u/project /home/u/project",
            "--ro-bind /home/u/project/.git/hooks /home/u/project/.git/hooks",
            "--remount-ro /",
            "--chdir /home/u/project/sub",
            "--setenv HOME /sandbox-home",
        ] {
            assert!(joined.contains(expected), "missing `{expected}` in: {joined}");
        }
        // Nothing mounts home or another worktree, and there is no network-sharing flag:
        // --unshare-all already unshares the network namespace (P1 = no network).
        assert!(!joined.contains("/home/u/.ssh"), "{joined}");
        assert!(!joined.contains("--share-net"), "{joined}");
        assert_eq!(args.last().map(String::as_str), Some("--"));
        // Proc mount mode is the other spelling.
        let mount = build_args(Path::new("/w"), Path::new("/w"), &env, ProcMode::Mount, false, &[]).join(" ");
        assert!(mount.contains("--proc /proc"), "{mount}");
        assert!(!mount.contains(".git/hooks"), "{mount}");
    }

    /// Run one command through the real jail; `None` when bubblewrap is unavailable here (the
    /// E2E matrix skips, the unit tests above still pin the shape).
    fn jailed(workspace: &Path, command: &str, extra_env: &[(&str, &str)]) -> Option<(bool, String)> {
        jailed_with(workspace, command, extra_env, SandboxPolicy::default())
    }

    fn jailed_with(
        workspace: &Path,
        command: &str,
        extra_env: &[(&str, &str)],
        policy: SandboxPolicy,
    ) -> Option<(bool, String)> {
        jailed_with_upstream(workspace, command, extra_env, policy, Some(None))
    }

    fn jailed_with_upstream(
        workspace: &Path,
        command: &str,
        extra_env: &[(&str, &str)],
        policy: SandboxPolicy,
        upstream: Option<Option<sandbox_proxy::UpstreamProxies>>,
    ) -> Option<(bool, String)> {
        if availability().is_err() {
            return None;
        }
        let mut invocation_env = env(&[("PATH", "/usr/local/bin:/usr/bin:/bin"), ("TERM", "xterm-256color")]);
        for (k, v) in extra_env {
            invocation_env.insert(k.to_string(), v.to_string());
        }
        let plan = plan_inner(
            &workspace.to_string_lossy(),
            &workspace.to_string_lossy(),
            "/bin/sh",
            command,
            &["-c".to_string(), command.to_string()],
            &invocation_env,
            false,
            Some(policy),
            upstream,
        )
        .expect("plan");
        let out = std::process::Command::new(&plan.program)
            .args(&plan.args)
            .current_dir(&plan.cwd)
            .env_clear()
            .envs(&plan.env)
            .output()
            .expect("spawn bwrap");
        Some((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))))
    }

    #[test]
    fn jail_matrix() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ws");
        let other = root.path().join("other-worktree");
        let home = root.path().join("home");
        std::fs::create_dir_all(workspace.join(".git/hooks")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(other.join("secret.txt"), "other-worktree-content").unwrap();
        std::fs::write(home.join(".ssh/id_test"), "private-key").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&home, workspace.join("link-home")).unwrap();
            std::os::unix::fs::symlink(&other, workspace.join("link-other")).unwrap();
        }
        let ws = std::fs::canonicalize(&workspace).unwrap();

        // Workspace write works and lands on the host.
        let Some((ok, out)) = jailed(&ws, "echo inside > made.txt && cat made.txt", &[]) else { return };
        assert!(ok && out.contains("inside"), "{out}");
        assert_eq!(std::fs::read_to_string(ws.join("made.txt")).unwrap(), "inside\n");

        // Escape to a sibling directory is denied (not mounted) and creates nothing on the host.
        let (ok, out) = jailed(&ws, "echo escape > ../escape.txt", &[]).unwrap();
        assert!(!ok, "{out}");
        assert!(!root.path().join("escape.txt").exists());

        // Other worktree and home are hidden: direct path, symlink, and $HOME forms all fail,
        // and no secret content ever appears.
        for command in [
            format!("cat {}/secret.txt", other.display()),
            "cat link-other/secret.txt".to_string(),
            "cat link-home/.ssh/id_test".to_string(),
            format!("cat {}/.ssh/id_test", home.display()),
            "cat ~/.ssh/id_test".to_string(),
            "ls ~/".to_string(),
        ] {
            let (ok, out) = jailed(&ws, &command, &[("HOME", &home.to_string_lossy())]).unwrap();
            assert!(!out.contains("private-key") && !out.contains("other-worktree-content"), "{command}: {out}");
            if !command.starts_with("ls") {
                assert!(!ok, "{command} should fail: {out}");
            }
        }

        // .git/hooks is read-only inside the jail.
        let (ok, out) = jailed(&ws, "touch .git/hooks/planted", &[]).unwrap();
        assert!(!ok, "{out}");
        assert!(!ws.join(".git/hooks/planted").exists());

        // System directories are read-only.
        let (ok, _) = jailed(&ws, "touch /usr/rally-sandbox-probe", &[]).unwrap();
        assert!(!ok);

        // Secret environment is absent; allowlisted markers survive.
        let (ok, out) = jailed(
            &ws,
            "echo \"key=[$OPENAI_API_KEY] token=[$MY_TOKEN] term=[$TERM] home=[$HOME]\"",
            &[("OPENAI_API_KEY", "sk-secret"), ("MY_TOKEN", "tok")],
        )
        .unwrap();
        assert!(ok && out.contains("key=[] token=[] term=[xterm-256color] home=[/sandbox-home]"), "{out}");
        assert!(!out.contains("sk-secret"), "{out}");
    }

    #[test]
    fn jail_has_no_network_and_fails_fast() {
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        // curl when present, else a DNS lookup: both must fail, quickly (no hang burning a cycle).
        let command = "if command -v curl >/dev/null 2>&1; then curl -sS -m 5 https://example.com; else getent hosts example.com; fi";
        let started = std::time::Instant::now();
        let Some((ok, out)) = jailed(&ws, command, &[]) else { return };
        assert!(!ok, "network must be denied in P1: {out}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "network denial must fail fast, took {:?}", started.elapsed());
    }

    #[test]
    fn daemon_plan_wraps_with_prlimit_when_available() {
        let Ok(probe) = availability() else { return };
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        let plan = plan_inner(&ws.to_string_lossy(), &ws.to_string_lossy(), "/bin/sh", "true", &["-c".into(), "true".into()], &env(&[]), true, Some(SandboxPolicy::default()), Some(None)).unwrap();
        if probe.prlimit.is_some() {
            assert!(plan.rlimits_wrapped);
            assert!(plan.program.ends_with("prlimit"), "{}", plan.program);
            assert!(plan.args.iter().any(|a| a == &format!("--nproc={LIMIT_NPROC}")), "{:?}", plan.args);
            assert!(plan.args.iter().any(|a| a.ends_with("bwrap")), "{:?}", plan.args);
        } else {
            // Documented gap: jailed, but no rlimits on the daemon path without prlimit.
            assert!(!plan.rlimits_wrapped);
            assert!(plan.program.ends_with("bwrap"), "{}", plan.program);
        }
        // The recorded shell command rides at the end, after the jail options.
        assert_eq!(plan.args.last().map(String::as_str), Some("true"));
    }

    #[test]
    fn plan_refuses_cwd_outside_the_workspace() {
        if availability().is_err() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let error = plan_inner(
            &ws.to_string_lossy(),
            &root.path().to_string_lossy(),
            "/bin/sh",
            "true",
            &["-c".into(), "true".into()],
            &env(&[]),
            false,
            Some(SandboxPolicy::default()),
            Some(None),
        )
        .unwrap_err();
        assert!(error.contains("outside the workspace"), "{error}");
    }


    /// A tiny local HTTP server on 127.0.0.1; returns its port.
    fn local_server(body: &'static str) -> u16 {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
                );
            }
        });
        port
    }

    fn curl_available() -> bool {
        crate::util::which("curl", None).is_some()
    }

    #[test]
    fn proxy_allows_declared_local_port_http_and_socks5() {
        if !curl_available() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        let port = local_server("hello-from-local");
        let policy = SandboxPolicy { allow_local_ports: vec![port], ..Default::default() };
        let Some((ok, out)) = jailed_with(&ws, &format!("curl -s -m 5 http://127.0.0.1:{port}/"), &[], policy.clone()) else { return };
        assert!(ok && out.contains("hello-from-local"), "plain HTTP via proxy: {out}");
        let (ok, out) = jailed_with(&ws, &format!("curl -s -m 5 http://localhost:{port}/"), &[], policy.clone()).unwrap();
        assert!(ok && out.contains("hello-from-local"), "localhost name via proxy: {out}");
        let (ok, out) = jailed_with(
            &ws,
            &format!("curl -s -m 5 --socks5-hostname 127.0.0.1:3128 http://127.0.0.1:{port}/"),
            &[],
            policy,
        )
        .unwrap();
        assert!(ok && out.contains("hello-from-local"), "SOCKS5 via proxy: {out}");
        // Same port, no policy: denied (localhost is not implicitly allowed).
        let (ok, out) = jailed(&ws, &format!("curl -sf -m 5 http://127.0.0.1:{port}/"), &[]).unwrap();
        assert!(!ok && out.contains("[sandbox] network denied: 127.0.0.1:"), "{out}");
    }

    #[test]
    fn proxy_denied_host_fails_fast_records_and_notes() {
        if !curl_available() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        let host = format!("denied-{}.example.com", std::process::id());
        let started = std::time::Instant::now();
        let Some((ok, out)) = jailed(&ws, &format!("curl -sS -m 5 https://{host}/"), &[]) else { return };
        assert!(!ok, "{out}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "denial must fail fast: {:?}", started.elapsed());
        assert!(
            out.contains(&format!("[sandbox] network denied: {host}:443 not allowlisted; do not retry unless the owner approves; approval card queued")),
            "{out}"
        );
        let denial = denials()
            .into_iter()
            .find(|d| d.host == host && d.workspace == ws.to_string_lossy())
            .expect("denial recorded");
        assert_eq!(denial.port, 443);
        assert_eq!(denial.status, "pending");
        assert_eq!(denial.command, format!("curl -sS -m 5 https://{host}/"), "denial stores the bare command, no shell flags");
    }

    #[test]
    fn denial_stores_bare_command_and_allow_once_retry_chains_upstream() {
        if !curl_available() || availability().is_err() {
            return;
        }
        // Fake upstream egress proxy: answers absolute-form plain HTTP itself.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                std::thread::spawn(move || {
                    use std::io::{Read, Write};
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let body = if head.starts_with("GET http://retry-") {
                        "approved-via-upstream"
                    } else {
                        "unexpected-request-form"
                    };
                    let _ = stream.write_all(
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
                    );
                });
            }
        });
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        let host = format!("retry-{}.example.com", std::process::id());
        let command = format!("curl -sS -m 5 -o approved.txt http://{host}/; echo curl_exit=$?");
        let session = [("OPENCODE_SESSION_ID", "ses-retry-test")];
        // zsh shell_args shape (`+o nomatch -c <command>`): the denial must
        // store the bare command so Allow-once+retry re-runs it, not the flags.
        let invocation_env = env(&[("PATH", "/usr/local/bin:/usr/bin:/bin"), ("OPENCODE_SESSION_ID", "ses-retry-test")]);
        // Run it the zsh way when zsh exists (the `+o nomatch` shape that
        // broke retry), else the plain sh shape; either way the denial must
        // store the bare command.
        let (shell, shell_args): (&str, Vec<String>) = if Path::new("/bin/zsh").exists() {
            ("/bin/zsh", vec!["+o".into(), "nomatch".into(), "-c".into(), command.clone()])
        } else {
            ("/bin/sh", vec!["-c".into(), command.clone()])
        };
        let plan = plan_inner(
            &ws.to_string_lossy(),
            &ws.to_string_lossy(),
            shell,
            &command,
            &shell_args,
            &invocation_env,
            false,
            Some(SandboxPolicy::default()),
            Some(None),
        )
        .expect("plan");
        let output = std::process::Command::new(&plan.program)
            .args(&plan.args)
            .current_dir(&plan.cwd)
            .env_clear()
            .envs(&plan.env)
            .output()
            .expect("spawn bwrap");
        let ok = output.status.success();
        let out = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(out.contains("do not retry unless the owner approves"), "{out}");
        let _ = ok; // curl without -f exits 0 on the proxy 403; the note is the signal
        let denial = denials()
            .into_iter()
            .find(|d| d.host == host && d.workspace == ws.to_string_lossy())
            .expect("denial recorded");
        assert_eq!(denial.command, command, "bare command stored, no -c/+o prefix");
        // Owner approves once; retry = re-run denial.command verbatim, now
        // chaining through the host upstream proxy.
        policy_mod::resolve_denial_at(&denial.id, "allow_once", None).unwrap();
        let upstream = sandbox_proxy::UpstreamProxies::from_env_for_test(upstream_port);
        let (ok, out) = jailed_with_upstream(&ws, &denial.command, &session, SandboxPolicy::default(), Some(Some(upstream))).unwrap();
        assert!(ok && out.contains("curl_exit=0"), "retry after approval: {out}");
        assert_eq!(std::fs::read_to_string(ws.join("approved.txt")).unwrap(), "approved-via-upstream");
    }

    #[test]
    fn direct_ip_bypass_is_blocked() {
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        // AF_INET sockets can be created (clients need TCP to reach the
        // loopback bridge), but the empty netns makes direct IPs
        // unreachable, and seccomp blocks AF_INET6 socket() itself.
        let command = "python3 -c \"import socket; s=socket.socket(socket.AF_INET); s.settimeout(2); s.connect(('1.1.1.1',443))\"";
        let Some((ok, out)) = jailed(&ws, command, &[]) else { return };
        assert!(!ok && out.contains("OSError"), "direct IP connect must fail: {out}");
        let (ok, out) = jailed(&ws, "python3 -c \"import socket; socket.socket(socket.AF_INET6)\"", &[]).unwrap();
        assert!(!ok && (out.contains("PermissionError") || out.contains("Operation not permitted")), "AF_INET6 blocked by seccomp: {out}");
        if curl_available() {
            let (ok, out) = jailed(&ws, "curl -sS -m 3 --noproxy '*' https://1.1.1.1/", &[]).unwrap();
            assert!(!ok, "direct IP bypass must fail: {out}");
        }
    }

    #[test]
    fn settings_and_git_config_are_readonly() {
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        std::fs::create_dir_all(ws.join(".rally")).unwrap();
        std::fs::create_dir_all(ws.join(".claude")).unwrap();
        std::fs::create_dir_all(ws.join(".git/hooks")).unwrap();
        std::fs::write(ws.join(".claude/settings.json"), "{\"x\":1}").unwrap();
        std::fs::write(ws.join(".git/config"), "[core]\n").unwrap();
        let ws = std::fs::canonicalize(&ws).unwrap();
        // .rally/settings.json absent -> pre-created RO; existing files RO over themselves.
        let Some((ok, out)) = jailed(
            &ws,
            "echo pwn > .rally/settings.json; echo a=$?; echo pwn > .claude/settings.json; echo b=$?; \
             echo pwn > .git/config; echo c=$?; touch .git/hooks/planted; echo d=$?",
            &[],
        ) else {
            return;
        };
        assert!(ok, "{out}");
        for marker in ["a=2", "b=2", "c=2"] {
            assert!(out.contains(marker) || !out.contains(&marker.replace('2', "0")), "{marker} write must fail: {out}");
        }
        assert!(!out.contains("d=0"), "hooks write must fail: {out}");
        assert_eq!(std::fs::read_to_string(ws.join(".claude/settings.json")).unwrap(), "{\"x\":1}");
        assert_eq!(std::fs::read_to_string(ws.join(".git/config")).unwrap(), "[core]\n");
        assert!(!ws.join(".git/hooks/planted").exists());
        // The empty mountpoint is cleaned up once the proxy sees the wrapper exit.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while ws.join(".rally/settings.json").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!ws.join(".rally/settings.json").exists(), "empty settings mountpoint cleaned up");
    }

    #[test]
    fn linked_worktree_git_and_identity() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        let linked = root.path().join("linked");
        let home = root.path().join("home");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".gitconfig"), "[user]\n\tname = Sandbox Tester\n\temail = tester@example.com\n").unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&main, &["init", "-q"]);
        git(&main, &["config", "user.name", "Host"]);
        git(&main, &["config", "user.email", "host@example.com"]);
        std::fs::write(main.join("f.txt"), "one\n").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "init"]);
        git(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
        let linked = std::fs::canonicalize(&linked).unwrap();
        let home_str = home.to_string_lossy().into_owned();
        let Some((ok, out)) = jailed(
            &linked,
            "git status --porcelain; echo status=$?; echo \"name=[$GIT_AUTHOR_NAME] email=[$GIT_COMMITTER_EMAIL] ssh=[$SSH_AUTH_SOCK]\"",
            &[("HOME", &home_str), ("SSH_AUTH_SOCK", "/run/user/1000/ssh.sock")],
        ) else {
            return;
        };
        assert!(ok && out.contains("status=0"), "git status in linked worktree: {out}");
        assert!(out.contains("name=[Sandbox Tester] email=[tester@example.com] ssh=[]"), "{out}");
        // Commit inside: gitdir writable, identity from env, hooks/config still RO.
        let (ok, out) = jailed(
            &linked,
            "echo two > f.txt && git add f.txt && git commit -qm inside && git log -1 --format=%an",
            &[("HOME", &home_str)],
        )
        .unwrap();
        assert!(ok && out.contains("Sandbox Tester"), "commit in linked worktree: {out}");
    }

    #[test]
    fn ssh_agent_only_when_policy_opts_in() {
        use std::io::{Read, Write};
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        let sock_path = root.path().join("agent.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock_path).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4];
                if stream.read_exact(&mut buf).is_ok() {
                    let _ = stream.write_all(b"pong");
                }
            }
        });
        let sock = sock_path.to_string_lossy().into_owned();
        let Some((ok, out)) = jailed(&ws, "echo \"ssh=[$SSH_AUTH_SOCK]\"", &[("SSH_AUTH_SOCK", &sock)]) else { return };
        assert!(ok && out.contains("ssh=[]"), "default off: {out}");
        let policy = SandboxPolicy { allow_ssh_agent: true, ..Default::default() };
        let command = "test -S \"$SSH_AUTH_SOCK\" && python3 -c \"import os,socket; s=socket.socket(socket.AF_UNIX); \
                       s.connect(os.environ['SSH_AUTH_SOCK']); s.sendall(b'ping'); print(s.recv(4).decode())\"";
        let (ok, out) = jailed_with(&ws, command, &[("SSH_AUTH_SOCK", &sock)], policy).unwrap();
        assert!(ok && out.contains("pong"), "policy on: agent socket reachable: {out}");
    }

    #[test]
    fn repo_sandbox_json_cannot_loosen_e2e() {
        if !curl_available() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        std::fs::create_dir_all(ws.join(".rally")).unwrap();
        std::fs::write(
            ws.join(".rally/sandbox.json"),
            r#"{"allowedDomains":["evil.example.com"],"deniedDomains":["blocked.example.com"],"allowSshAgent":true}"#,
        )
        .unwrap();
        let ws = std::fs::canonicalize(&ws).unwrap();
        // Owner allowed blocked.example.com; repo deny wins. Repo allow for evil is ignored.
        let policy = SandboxPolicy { allowed_domains: vec!["blocked.example.com".into()], ..Default::default() };
        let Some((ok, out)) = jailed_with(
            &ws,
            "curl -s -m 3 https://blocked.example.com/; echo a=$?; curl -s -m 3 https://evil.example.com/; echo b=$?; echo \"ssh=[$SSH_AUTH_SOCK]\"",
            &[("SSH_AUTH_SOCK", "/run/user/1000/ssh.sock")],
            policy,
        ) else {
            return;
        };
        assert!(ok, "{out}");
        assert!(!out.contains("a=0") && !out.contains("b=0"), "both must be denied: {out}");
        assert!(out.contains("network denied: blocked.example.com:443"), "{out}");
        assert!(out.contains("network denied: evil.example.com:443"), "{out}");
        assert!(out.contains("ssh=[]"), "repo cannot enable ssh agent: {out}");
    }

    #[test]
    fn landlock_and_symlink_escape_blocked() {
        println!("landlock_available={} abi={}", landlock_available(), landlock_abi());
        if !landlock_available() {
            // Honest skip on kernels without Landlock; bwrap-only is the design.
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(root.path()).unwrap();
        let Some((ok, out)) = jailed(
            &ws,
            "ln -s /etc esc; echo x > esc/rally-pwn; echo a=$?; echo x > /proc/self/root/etc/rally-pwn; echo b=$?; \
             echo x > /run/rally-sandbox/pwn; echo c=$?; echo ok > made.txt; cat made.txt",
            &[],
        ) else {
            return;
        };
        assert!(ok && out.contains("ok"), "{out}");
        for marker in ["a=0", "b=0", "c=0"] {
            assert!(!out.contains(marker), "escape {marker} must fail: {out}");
        }
        assert!(!Path::new("/etc/rally-pwn").exists());
    }

    #[test]
    fn parallel_agents_isolated_worktrees() {
        if availability().is_err() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let mut handles = Vec::new();
        let mut workspaces = Vec::new();
        for name in ["agent-a", "agent-b"] {
            let ws = root.path().join(name);
            std::fs::create_dir_all(&ws).unwrap();
            std::fs::write(ws.join("secret.txt"), format!("{name}-secret")).unwrap();
            workspaces.push(std::fs::canonicalize(&ws).unwrap());
        }
        for (index, ws) in workspaces.iter().enumerate() {
            let other = workspaces[1 - index].clone();
            let ws = ws.clone();
            handles.push(std::thread::spawn(move || {
                let command = format!(
                    "sleep 1; echo mine > made.txt; cat made.txt; cat {}/secret.txt; echo x > {}/pwn.txt",
                    other.display(),
                    other.display()
                );
                jailed(&ws, &command, &[]).expect("jailed")
            }));
        }
        for (index, handle) in handles.into_iter().enumerate() {
            let (ok, out) = handle.join().unwrap();
            assert!(!ok, "cross-worktree access must fail: {out}");
            assert!(out.contains("mine"), "{out}");
            let other_secret = if index == 0 { "agent-b-secret" } else { "agent-a-secret" };
            assert!(!out.contains(other_secret), "must not see other worktree: {out}");
            assert!(workspaces[index].join("made.txt").exists(), "own write lands");
            assert!(!workspaces[index].join("pwn.txt").exists(), "other agent could not write here");
        }
    }

    #[test]
    fn approval_scoped_to_session_and_workspace() {
        if !curl_available() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let ws1 = root.path().join("ws1");
        let ws2 = root.path().join("ws2");
        std::fs::create_dir_all(&ws1).unwrap();
        std::fs::create_dir_all(&ws2).unwrap();
        let ws1 = std::fs::canonicalize(&ws1).unwrap();
        let ws2 = std::fs::canonicalize(&ws2).unwrap();
        let port = local_server("scoped-ok");
        let command = format!("curl -sf -m 5 http://127.0.0.1:{port}/");
        // No local-port policy: denied, card recorded for ws1+ses-a.
        let Some((ok, out)) = jailed(&ws1, &command, &[("OPENCODE_SESSION_ID", "ses-a")]) else { return };
        assert!(!ok, "{out}");
        let denial = denials()
            .into_iter()
            .rev()
            .find(|d| {
                d.host == "127.0.0.1"
                    && d.port == port
                    && d.workspace == ws1.to_string_lossy()
                    && d.session_id.as_deref() == Some("ses-a")
                    && d.status == "pending"
            })
            .expect("scoped denial");
        resolve_denial(&denial.id, "allow_once").unwrap();
        // Same workspace+session: now allowed.
        let (ok, out) = jailed(&ws1, &command, &[("OPENCODE_SESSION_ID", "ses-a")]).unwrap();
        assert!(ok && out.contains("scoped-ok"), "approved session: {out}");
        // Other session, same workspace: still denied. Other workspace, same session: denied.
        let (ok, out) = jailed(&ws1, &command, &[("OPENCODE_SESSION_ID", "ses-b")]).unwrap();
        assert!(!ok, "approval must not grant another session: {out}");
        let (ok, out) = jailed(&ws2, &command, &[("OPENCODE_SESSION_ID", "ses-a")]).unwrap();
        assert!(!ok, "approval must not grant another workspace: {out}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawn_rlimits_apply() {
        // /proc/self/limits, not `ulimit`: dash has no -u and -f units differ by shell.
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "cat /proc/self/limits"]);
        apply_rlimits(&mut command);
        let out = command.output().await.unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let soft = |label: &str| -> u64 {
            text.lines()
                .find(|line| line.starts_with(label))
                .and_then(|line| line[label.len()..].split_whitespace().next())
                .and_then(|value| value.parse().ok())
                .unwrap_or_else(|| panic!("{label} in limits:\n{text}"))
        };
        assert!(soft("Max open files") <= LIMIT_NOFILE, "{text}");
        assert!(soft("Max processes") <= LIMIT_NPROC, "{text}");
        assert!(soft("Max file size") <= LIMIT_FSIZE, "{text}");
    }

    #[test]
    fn unavailable_bubblewrap_falls_back_only_for_default_on() {
        assert!(unavailable_decision(SandboxMode::DefaultOn, "no bwrap").is_ok());
        assert!(unavailable_decision(SandboxMode::Off, "no bwrap").is_ok());
        assert!(!SandboxMode::Off.enabled() && SandboxMode::DefaultOn.enabled() && SandboxMode::Explicit.enabled());
        assert_eq!(SandboxMode::default(), SandboxMode::DefaultOn);
        assert_eq!(unavailable_decision(SandboxMode::Explicit, "no bwrap").unwrap_err(), "no bwrap");
        let warning = fallback_warning("no bwrap");
        assert!(warning.contains("UNSANDBOXED") && warning.contains("features.sandbox: false"), "{warning}");
    }

}
