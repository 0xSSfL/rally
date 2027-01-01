//! Dependency-aware scheduling for one step's tool calls, wired into
//! `step.rs`: each call waits only for earlier calls it conflicts with
//! ([`Call::depends_on`]), so independent calls keep streaming parallelism
//! while conflicting pairs keep provider call order. Default-on;
//! `RALLY_TOOL_SCHEDULE=legacy` restores all-parallel execution.
//!
//! Inspiration (mechanism only, no code copied): Gemini CLI's scheduler runs
//! read-only calls in parallel, forces edit/`update_topic`-style calls through
//! sequential barriers, and honours a model-facing `wait_for_previous` flag
//! (`packages/core/src/scheduler/`, Apache-2.0). Rally today spawns every call
//! in a step concurrently (`rally-core/src/step.rs::start_tools`), so a batch
//! like `edit(a.rs) + read(a.rs) + edit(a.rs)` races: the read may observe the
//! post-edit file and the second edit may fail on a stale `oldString`, costing
//! a whole extra model turn to repair.
//!
//! This module is a pure planner. The live wiring uses per-call dependency
//! gates (finer than waves: a call starts as soon as its own prerequisites
//! settle, not when a whole wave does); [`plan`] keeps the wave view for
//! diagnostics and tests. Dependencies only ever point at earlier calls, so
//! the graph is acyclic by construction — no deadlock, and a waiting call
//! holds no lock while it waits.

use serde_json::Value;

/// Scheduling mode. Default is dependency-aware barriers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Legacy all-parallel behaviour (explicit rollback only).
    Legacy,
    /// Dependency-aware ordering (see module docs).
    #[default]
    Barriers,
}

impl Mode {
    /// Parse an env/config value. Only an explicit legacy/off value disables
    /// dependency ordering; anything else (including typos and unset) keeps
    /// the safe default.
    pub fn from_value(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("legacy") | Some("off") | Some("0") | Some("false") => Mode::Legacy,
            _ => Mode::Barriers,
        }
    }

    /// `RALLY_TOOL_SCHEDULE=legacy` restores all-parallel execution.
    pub fn from_env() -> Self {
        Self::from_value(std::env::var("RALLY_TOOL_SCHEDULE").ok().as_deref())
    }
}

/// Side-effect class of a tool call, as far as scheduling cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No side effects; parallel-safe against other reads.
    Read,
    /// Mutates the paths in [`Call::paths`].
    Write,
    /// Arbitrary side effects (shell, code-mode execute): a full barrier.
    Shell,
    /// Subagent spawn: parallel with other subagents and reads (explore
    /// while it works), ordered against writes/shell so a reviewer sees
    /// the edit it reviews and a later write sees the subagent's work.
    Subagent,
    /// In-app browser: one shared tab state, so browser calls serialize
    /// against each other and against writes/shell that change what the
    /// page serves; parallel with reads. (Today browser ops run through
    /// code-mode `execute`, already a shell barrier; this covers a direct
    /// browser tool if one is ever advertised.)
    Browser,
    /// Unknown/plugin/MCP tool: parallel by default (legacy behaviour),
    /// serialized only on a path conflict with a write.
    Other,
}

/// Classify by tool name. Names are Rally's direct tools plus common aliases
/// from other harnesses, so plugin/MCP names that match still classify.
pub fn classify(name: &str) -> Kind {
    // MCP/plugin tools are namespaced (`server_tool`); only exact direct-tool
    // names classify, everything else is a conservative barrier.
    match name {
        "read" | "grep" | "glob" | "list" | "ls" | "webfetch" | "websearch" | "skill"
        | "question" | "todoread" | "repomap" | "list_mcp_resources" | "read_mcp_resource"
        | "list_agents" | "team_members" | "team_task_list" | "team_task_get" | "claims" => {
            Kind::Read
        }
        "edit" | "write" | "patch" | "apply_patch" | "multiedit" => Kind::Write,
        "bash" | "shell" | "execute" => Kind::Shell,
        "subagent" | "task" => Kind::Subagent,
        "browser" => Kind::Browser,
        _ => Kind::Other,
    }
}

/// Direct tools that steer existing agents/team state rather than touching
/// the workspace; they must never queue behind a running subagent.
fn is_control_plane(name: &str) -> bool {
    matches!(
        name,
        "send_message"
            | "interrupt_agent"
            | "wait_agent"
            | "claim"
            | "release"
            | "team_open"
            | "team_close"
            | "team_task_create"
            | "team_task_update"
            | "team_review_update"
            | "todowrite"
    )
}

/// One tool call, reduced to what scheduling needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    pub kind: Kind,
    /// Normalized paths the call reads or writes (empty = unknown/none).
    pub paths: Vec<String>,
    /// Model-facing opt-in: run only after every earlier call finished
    /// (Gemini CLI's `wait_for_previous`).
    pub wait_for_previous: bool,
}

impl Call {
    pub fn new(name: impl Into<String>, paths: Vec<String>) -> Self {
        let name = name.into();
        let kind = classify(&name);
        Self {
            name,
            kind,
            paths: paths.iter().map(|p| normalize_path(p)).collect(),
            wait_for_previous: false,
        }
    }

    /// Build from a tool name + JSON arguments, extracting the usual path
    /// fields (`filePath`, `path`, `file_path`, `paths[]`) and
    /// `wait_for_previous` when present.
    pub fn from_args(name: impl Into<String>, args: &Value) -> Self {
        let mut paths = Vec::new();
        for key in ["filePath", "path", "file_path"] {
            if let Some(p) = args.get(key).and_then(Value::as_str) {
                paths.push(p.to_string());
            }
        }
        if let Some(list) = args.get("paths").and_then(Value::as_array) {
            paths.extend(list.iter().filter_map(Value::as_str).map(str::to_string));
        }
        // `patch` carries its targets in the patch text headers.
        if let Some(text) = args.get("patchText").and_then(Value::as_str) {
            for line in text.lines() {
                for prefix in ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "] {
                    if let Some(path) = line.strip_prefix(prefix) {
                        paths.push(path.trim().to_string());
                    }
                }
            }
        }
        // Tree reads default to the session directory when `path` is
        // omitted; without this the common `grep{pattern}` form would
        // race every write in the batch.
        let name = name.into();
        if paths.is_empty() && matches!(name.as_str(), "grep" | "glob" | "repomap") {
            paths.push(".".to_string());
        }
        let mut call = Self::new(name, paths);
        call.wait_for_previous = args
            .get("wait_for_previous")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        call
    }

    fn is_barrier(&self) -> bool {
        // Shell/execute: arbitrary side effects. Write with no known target:
        // cannot prove disjointness, so it barriers too.
        self.kind == Kind::Shell || (self.kind == Kind::Write && self.paths.is_empty())
    }

    /// True if `self` (the later call) must wait for `earlier` to settle
    /// before it starts, so the pair observes provider call order.
    pub fn depends_on(&self, earlier: &Call) -> bool {
        if self.wait_for_previous {
            return true;
        }
        if self.is_barrier() || earlier.is_barrier() {
            return true;
        }
        // One shared browser tab / one user question at a time.
        if self.kind == Kind::Browser && matches!(earlier.kind, Kind::Browser | Kind::Write) {
            return true;
        }
        if earlier.kind == Kind::Browser && self.kind == Kind::Write {
            return true;
        }
        if self.name == "question" && earlier.name == "question" {
            return true;
        }
        // Subagents run in parallel with each other and with reads, but a
        // subagent after a write must see that write, and a later write
        // must see the subagent's work. Control-plane calls for existing
        // agents (message/interrupt/claim/team board/todo) never wait for
        // a subagent: gating an interrupt behind the run it should stop
        // would defeat it.
        if self.kind == Kind::Subagent {
            return earlier.kind == Kind::Write;
        }
        if earlier.kind == Kind::Subagent {
            return self.kind != Kind::Read && !is_control_plane(&self.name);
        }
        // Path conflict involving a write (read-after-write and
        // write-after-read both change what the model sees versus
        // sequential order). Directory/file ancestry counts: `grep src`
        // observes `edit src/a.rs`.
        if self.kind == Kind::Write || earlier.kind == Kind::Write {
            return self
                .paths
                .iter()
                .any(|p| earlier.paths.iter().any(|q| paths_overlap(p, q)));
        }
        false
    }

    fn conflicts_with(&self, earlier: &Call) -> bool {
        self.depends_on(earlier)
    }
}

/// True when two normalized paths are equal or one is an ancestor
/// directory of the other.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    if a == b || a == "." || b == "." || a == "/" || b == "/" {
        return true;
    }
    if a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
    {
        return true;
    }
    // Relative vs absolute identity (`src/a.rs` from a patch header vs
    // `/repo/src/a.rs` from read/edit): suffix overlap. A false positive
    // only costs parallelism, which is the safe direction.
    let (rel, abs) = if a.starts_with('/') && !b.starts_with('/') {
        (b, a)
    } else if b.starts_with('/') && !a.starts_with('/') {
        (a, b)
    } else {
        return false;
    };
    let rel = rel.strip_prefix("~/").unwrap_or(rel);
    // Any suffix of the absolute path that equals the relative path or is
    // an ancestor directory of it (and vice versa for a relative dir
    // against an absolute file).
    let abs_parts: Vec<&str> = abs.trim_start_matches('/').split('/').collect();
    (1..=abs_parts.len()).any(|k| {
        let suffix = abs_parts[abs_parts.len() - k..].join("/");
        suffix == rel
            || rel.strip_prefix(&suffix).is_some_and(|rest| rest.starts_with('/'))
            || suffix.strip_prefix(rel).is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Normalize for comparison only (never for display): unify separators, drop
/// `./` prefixes and duplicate slashes. Case is preserved — filesystems here
/// are case-sensitive, and folding case would only add false conflicts.
pub fn normalize_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for part in path.trim().replace('\\', "/").split('/') {
        match part {
            "" | "." if !out.is_empty() => {}
            "" if out.is_empty() => out.push('/'),
            "." => {}
            ".." if !out.is_empty() && out != "/" && !out.ends_with("/..") => {
                // Lexical `a/../b` -> `b` (comparison only).
                match out.rfind('/') {
                    Some(0) => out.truncate(1),
                    Some(i) => out.truncate(i),
                    None => out.clear(),
                }
            }
            _ => {
                if !out.is_empty() && !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(part);
            }
        }
    }
    if out.is_empty() {
        ".".to_string()
    } else {
        out
    }
}

/// A scheduling plan: waves of call indices, in execution order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub waves: Vec<Vec<usize>>,
    /// Pairs that barriers mode serialized because of a path conflict
    /// (0 in legacy mode). Diagnostic for evals, not a savings claim.
    pub conflicts_serialized: usize,
}

impl Plan {
    pub fn max_width(&self) -> usize {
        self.waves.iter().map(Vec::len).max().unwrap_or(0)
    }
}

/// Partition `calls` into waves. `max_parallel == 0` means unbounded width.
///
/// Barrier rules (mode [`Mode::Barriers`]):
/// - reads run together; writes to disjoint paths run together and with
///   reads of other paths (a deliberate relaxation of Gemini's all-edits
///   barrier — disjointness is provable from the arguments);
/// - a same-path pair involving a write is serialized in call order;
/// - shell / target-less-write calls are alone in their wave;
/// - `wait_for_previous` flushes the current wave first.
pub fn plan(calls: &[Call], mode: Mode, max_parallel: usize) -> Plan {
    if calls.is_empty() {
        return Plan {
            waves: Vec::new(),
            conflicts_serialized: 0,
        };
    }
    if mode == Mode::Legacy {
        let waves = chunk((0..calls.len()).collect(), max_parallel);
        return Plan {
            waves,
            conflicts_serialized: 0,
        };
    }

    let mut waves: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut conflicts = 0usize;

    let flush = |waves: &mut Vec<Vec<usize>>, current: &mut Vec<usize>| {
        if !current.is_empty() {
            waves.push(std::mem::take(current));
        }
    };

    for (i, call) in calls.iter().enumerate() {
        if call.wait_for_previous || call.is_barrier() {
            flush(&mut waves, &mut current);
            if call.is_barrier() {
                waves.push(vec![i]);
                continue;
            }
            // wait_for_previous non-barrier: starts a fresh wave below.
        } else if current.iter().any(|&j| call.conflicts_with(&calls[j])) {
            conflicts += current
                .iter()
                .filter(|&&j| call.conflicts_with(&calls[j]))
                .count();
            flush(&mut waves, &mut current);
        }
        if max_parallel > 0 && current.len() >= max_parallel {
            flush(&mut waves, &mut current);
        }
        current.push(i);
    }
    flush(&mut waves, &mut current);
    Plan {
        waves,
        conflicts_serialized: conflicts,
    }
}

/// Per-call prerequisites: `dependencies(calls)[i]` lists the earlier call
/// indices call `i` must wait for. This is what the live wiring gates on.
pub fn dependencies(calls: &[Call]) -> Vec<Vec<usize>> {
    calls
        .iter()
        .enumerate()
        .map(|(i, call)| (0..i).filter(|&j| call.depends_on(&calls[j])).collect())
        .collect()
}

fn chunk(indices: Vec<usize>, max_parallel: usize) -> Vec<Vec<usize>> {
    if max_parallel == 0 {
        return vec![indices];
    }
    indices.chunks(max_parallel).map(<[usize]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn calls(specs: &[(&str, &[&str])]) -> Vec<Call> {
        specs
            .iter()
            .map(|(name, paths)| {
                Call::new(*name, paths.iter().map(|p| p.to_string()).collect())
            })
            .collect()
    }

    #[test]
    fn legacy_is_one_wave_and_barriers_is_default() {
        let c = calls(&[("edit", &["a.rs"]), ("read", &["a.rs"]), ("bash", &[])]);
        assert_eq!(Mode::default(), Mode::Barriers);
        assert_eq!(plan(&c, Mode::Legacy, 0).waves, vec![vec![0, 1, 2]]);
        assert_eq!(Mode::from_value(None), Mode::Barriers);
        assert_eq!(Mode::from_value(Some("barrier")), Mode::Barriers); // typo keeps safe default
        assert_eq!(Mode::from_value(Some(" legacy ")), Mode::Legacy);
        assert_eq!(Mode::from_value(Some("off")), Mode::Legacy);
    }

    #[test]
    fn reads_and_disjoint_writes_stay_parallel() {
        let c = calls(&[
            ("read", &["a.rs"]),
            ("grep", &["src"]),
            ("edit", &["b.rs"]),
            ("write", &["c.rs"]),
            ("read", &["d.rs"]),
        ]);
        let p = plan(&c, Mode::Barriers, 0);
        assert_eq!(p.waves, vec![vec![0, 1, 2, 3, 4]]);
        assert_eq!(p.conflicts_serialized, 0);
    }

    #[test]
    fn same_path_write_pairs_serialize_in_order() {
        // The motivating race: edit + read + edit of one file.
        let c = calls(&[
            ("edit", &["a.rs"]),
            ("read", &["a.rs"]),
            ("edit", &["./a.rs"]), // normalization must catch this
            ("read", &["b.rs"]),
        ]);
        let p = plan(&c, Mode::Barriers, 0);
        assert_eq!(p.waves, vec![vec![0], vec![1], vec![2, 3]]);
        assert_eq!(p.conflicts_serialized, 2);
    }

    #[test]
    fn shell_and_targetless_write_are_barriers_unknown_stays_parallel() {
        let c = calls(&[
            ("read", &["a.rs"]),
            ("bash", &[]),
            ("read", &["b.rs"]),
            ("some_mcp_tool", &["c.rs"]),
            ("patch", &[]),
            ("read", &["d.rs"]),
        ]);
        let p = plan(&c, Mode::Barriers, 0);
        // Unknown MCP tool rides with the preceding read; patch with no
        // known target barriers alone.
        assert_eq!(p.waves, vec![vec![0], vec![1], vec![2, 3], vec![4], vec![5]]);
    }

    #[test]
    fn dependencies_point_only_backwards_and_cover_races() {
        let c = calls(&[
            ("edit", &["src/a.rs"]),
            ("read", &["src/a.rs"]),   // waits for edit
            ("read", &["other.rs"]),   // independent
            ("grep", &["src"]),        // directory observes edit
            ("subagent", &[]),         // reviewer sees the edit
            ("subagent", &[]),         // parallel with previous subagent
            ("read", &["src/a.rs"]),   // read after subagents: parallel (read)
            ("write", &["src/a.rs"]),  // waits for subagents + earlier write/read
            ("browser", &[]),          // waits for write
            ("browser", &[]),          // one tab at a time
        ]);
        let deps = dependencies(&c);
        assert_eq!(deps[0], Vec::<usize>::new());
        assert_eq!(deps[1], vec![0]);
        assert_eq!(deps[2], Vec::<usize>::new());
        assert_eq!(deps[3], vec![0]);
        assert_eq!(deps[4], vec![0]);
        assert_eq!(deps[5], vec![0]);
        assert_eq!(deps[6], vec![0]);
        assert_eq!(deps[7], vec![0, 1, 3, 4, 5, 6]);
        assert_eq!(deps[8], vec![0, 4, 5, 7]); // writes + subagents
        assert_eq!(deps[9], vec![0, 4, 5, 7, 8]);
        for (i, d) in deps.iter().enumerate() {
            assert!(d.iter().all(|&j| j < i), "dependency {i} must point backwards");
        }
    }

    #[test]
    fn tree_reads_default_to_session_dir_and_overlap_writes() {
        for name in ["grep", "glob", "repomap"] {
            let call = Call::from_args(name, &json!({"pattern": "x"}));
            assert_eq!(call.paths, vec!["."], "{name} defaults to session dir");
            let edit = Call::new("edit", vec!["src/a.rs".into()]);
            assert!(call.depends_on(&edit), "{name} after edit must wait");
            assert!(edit.depends_on(&call), "edit after {name} must wait");
        }
        assert!(paths_overlap(".", "src/a.rs"));
        assert!(paths_overlap("/", "/a.rs"));
        assert!(paths_overlap("src/a.rs", "/repo/src/a.rs"));
        assert!(paths_overlap("/repo/src", "src/a.rs"));
        assert!(paths_overlap("~/src/a.rs", "/home/u/src/a.rs"));
        assert!(!paths_overlap("src/a.rs", "/repo/other/a.rs"));
        assert_eq!(normalize_path("src/../a.rs"), "a.rs");
        assert_eq!(normalize_path("/repo/src/../a.rs"), "/repo/a.rs");
    }

    #[test]
    fn control_plane_never_waits_for_subagent() {
        let sub = Call::new("subagent", vec![]);
        for name in ["send_message", "interrupt_agent", "claim", "team_task_update", "todowrite"] {
            assert!(!Call::new(name, vec![]).depends_on(&sub), "{name} must not queue behind subagent");
        }
        assert!(Call::new("write", vec!["a.rs".into()]).depends_on(&sub));
        assert!(Call::new("shell", vec![]).depends_on(&sub));
    }

    #[test]
    fn patch_paths_come_from_patch_text() {
        let call = Call::from_args(
            "patch",
            &json!({"patchText": "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: src/b.rs\n+z\n*** End Patch"}),
        );
        assert_eq!(call.paths, vec!["src/a.rs", "src/b.rs"]);
        assert!(!call.is_barrier());
    }

    #[test]
    fn wait_for_previous_flushes_but_stays_parallel_after() {
        let mut c = calls(&[("read", &["a.rs"]), ("edit", &["b.rs"]), ("read", &["c.rs"])]);
        c[1].wait_for_previous = true;
        let p = plan(&c, Mode::Barriers, 0);
        assert_eq!(p.waves, vec![vec![0], vec![1, 2]]);
    }

    #[test]
    fn max_parallel_caps_width_in_both_modes() {
        let c = calls(&[
            ("read", &["a"]),
            ("read", &["b"]),
            ("read", &["c"]),
            ("read", &["d"]),
            ("read", &["e"]),
        ]);
        assert_eq!(plan(&c, Mode::Barriers, 2).waves, vec![vec![0, 1], vec![2, 3], vec![4]]);
        assert_eq!(plan(&c, Mode::Legacy, 2).waves, vec![vec![0, 1], vec![2, 3], vec![4]]);
        assert_eq!(plan(&c, Mode::Barriers, 2).max_width(), 2);
    }

    #[test]
    fn from_args_extracts_paths_and_flag() {
        let call = Call::from_args(
            "edit",
            &json!({"filePath": "src\\main.rs", "oldString": "x", "wait_for_previous": true}),
        );
        assert_eq!(call.kind, Kind::Write);
        assert_eq!(call.paths, vec!["src/main.rs"]);
        assert!(call.wait_for_previous);

        let call = Call::from_args("read", &json!({"paths": ["a.rs", "./b.rs"]}));
        assert_eq!(call.paths, vec!["a.rs", "b.rs"]);
        assert!(!call.wait_for_previous);
    }

    #[test]
    fn every_call_scheduled_exactly_once_in_order() {
        // Property-style sweep over a mixed batch: waves partition 0..n and
        // conflicting pairs keep call order (earlier wave index).
        let c = calls(&[
            ("read", &["a.rs"]),
            ("edit", &["a.rs"]),
            ("bash", &[]),
            ("read", &["a.rs"]),
            ("write", &["b.rs"]),
            ("edit", &["b.rs"]),
            ("grep", &["src"]),
        ]);
        let p = plan(&c, Mode::Barriers, 0);
        let flat: Vec<usize> = p.waves.iter().flatten().copied().collect();
        let mut sorted = flat.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..c.len()).collect::<Vec<_>>());
        let wave_of = |i: usize| p.waves.iter().position(|w| w.contains(&i)).unwrap();
        for i in 0..c.len() {
            for j in i + 1..c.len() {
                if c[j].conflicts_with(&c[i]) {
                    assert!(wave_of(i) < wave_of(j), "conflict {i}->{j} not ordered");
                }
            }
        }
    }

    #[test]
    fn empty_batch_plans_empty() {
        assert_eq!(plan(&[], Mode::Barriers, 0).waves.len(), 0);
        assert_eq!(plan(&[], Mode::Legacy, 0).max_width(), 0);
    }
}
