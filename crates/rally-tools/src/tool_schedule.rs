//! Unfinished, not shipped: dependency-aware scheduling for one step's tool calls
//! (Division 3 harvest). This is the one honest exception in this area — the planner
//! below is **not wired** into `step.rs::start_tools`, so no env value changes live
//! behaviour today. It stays opt-in until the wiring lands with cancel/run semantics
//! resolved and a paired eval; only then does it become default-on like the shipped
//! features. Do not present it as active.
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
//! This module is a pure planner: it partitions call indices into *waves*.
//! Calls inside a wave may run concurrently; waves run in order, so call order
//! is preserved for every conflicting pair. Because it is unwired (above), the
//! default mode stays [`Mode::Legacy`] (one wave = today's behaviour, byte-for-byte
//! the same spawn set) and `RALLY_TOOL_SCHEDULE=barriers` only selects the planner
//! mode for its tests / the future wiring.
//!
//! Wiring (one line in `lib.rs`: `pub mod tool_schedule;`, then in
//! `step.rs::start_tools` spawn wave by wave and `join_all` each wave) is left
//! to the integrating change so this file can land without touching files other
//! divisions own. Until then it is exercised by
//! `crates/rally-tools/tests/div3_tool_schedule.rs` via `#[path]`.

use serde_json::Value;

/// Scheduling mode. Default is legacy (all-parallel) while barriers are unwired/unfinished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Today's behaviour: every call in one wave.
    #[default]
    Legacy,
    /// Dependency-aware waves (see module docs).
    Barriers,
}

impl Mode {
    /// Parse an env/config value. Unknown values stay legacy: a typo must
    /// never silently change execution semantics.
    pub fn from_value(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("barriers") | Some("1") | Some("true") => Mode::Barriers,
            _ => Mode::Legacy,
        }
    }

    /// `RALLY_TOOL_SCHEDULE=barriers` selects the (unwired) planner mode; anything else is legacy.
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
    /// Arbitrary side effects (shell): a full barrier.
    Shell,
    /// Unknown tool: treated as a full barrier (conservative).
    Other,
}

/// Classify by tool name. Names are Rally's direct tools plus common aliases
/// from other harnesses, so plugin/MCP names that match still classify.
pub fn classify(name: &str) -> Kind {
    // MCP/plugin tools are namespaced (`server_tool`); only exact direct-tool
    // names classify, everything else is a conservative barrier.
    match name {
        "read" | "grep" | "glob" | "list" | "ls" | "webfetch" | "websearch" | "skill"
        | "question" | "todoread" => Kind::Read,
        "edit" | "write" | "patch" | "apply_patch" | "multiedit" => Kind::Write,
        "bash" | "shell" => Kind::Shell,
        _ => Kind::Other,
    }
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
        let mut call = Self::new(name, paths);
        call.wait_for_previous = args
            .get("wait_for_previous")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        call
    }

    fn is_barrier(&self) -> bool {
        // Shell/unknown: unknown side effects. Write with no known target:
        // cannot prove disjointness, so it barriers too.
        matches!(self.kind, Kind::Shell | Kind::Other)
            || (self.kind == Kind::Write && self.paths.is_empty())
    }

    /// True if running `self` concurrently with earlier call `earlier` could
    /// observe or cause a race. Read/read never conflicts; any same-path pair
    /// involving a write does (read-after-write and write-after-read both
    /// change what the model sees versus sequential order).
    fn conflicts_with(&self, earlier: &Call) -> bool {
        if self.kind == Kind::Read && earlier.kind == Kind::Read {
            return false;
        }
        self.paths.iter().any(|p| earlier.paths.contains(p))
    }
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
/// - shell / unknown / target-less-write calls are alone in their wave;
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
    fn legacy_is_one_wave_and_default() {
        let c = calls(&[("edit", &["a.rs"]), ("read", &["a.rs"]), ("bash", &[])]);
        assert_eq!(Mode::default(), Mode::Legacy);
        assert_eq!(plan(&c, Mode::Legacy, 0).waves, vec![vec![0, 1, 2]]);
        assert_eq!(Mode::from_value(None), Mode::Legacy);
        assert_eq!(Mode::from_value(Some("barrier")), Mode::Legacy); // typo-safe
        assert_eq!(Mode::from_value(Some(" barriers ")), Mode::Barriers);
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
    fn shell_unknown_and_targetless_write_are_barriers() {
        let c = calls(&[
            ("read", &["a.rs"]),
            ("bash", &[]),
            ("read", &["b.rs"]),
            ("some_mcp_tool", &["c.rs"]),
            ("patch", &[]),
            ("read", &["d.rs"]),
        ]);
        let p = plan(&c, Mode::Barriers, 0);
        assert_eq!(p.waves, vec![vec![0], vec![1], vec![2], vec![3], vec![4], vec![5]]);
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
