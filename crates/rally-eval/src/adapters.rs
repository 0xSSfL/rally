//! The adapter contract.
//!
//! An adapter turns a pinned dataset into the task list a run executes. The
//! framework ships one working adapter (the local manifest) and stubs for
//! Terminal-Bench (Harbor) and SWE-bench: their datasets are never vendored,
//! so an adapter may only read a dataset the user already has on disk.
//!
//! Adding a real adapter must not change the runner: it implements [`Adapter`],
//! maps its tasks into [`crate::manifest::Task`], and supplies its own
//! verifier command. The result always records the adapter's name and version.

use std::path::PathBuf;

use crate::manifest::{LoadedManifest, Task};

#[derive(Debug)]
pub enum AdapterError {
    /// The adapter needs an external dataset or configuration it does not have.
    NotConfigured(String),
    /// The dataset exists but is not usable.
    InvalidDataset(String),
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdapterError::NotConfigured(m) => write!(f, "adapter not configured: {m}"),
            AdapterError::InvalidDataset(m) => write!(f, "invalid dataset: {m}"),
        }
    }
}

impl std::error::Error for AdapterError {}

/// Where an adapter may read from.
#[derive(Debug, Clone)]
pub enum AdapterSource {
    /// rally's own pinned JSON manifest (the shipped stub adapter).
    LocalManifest(PathBuf),
    /// A dataset directory the user points at (Harbor/SWE-bench). Never inside
    /// another tool's data directory.
    ExternalDataset(PathBuf),
}

pub trait Adapter: Send + Sync {
    /// Stable, non-empty identifier recorded in every result.
    fn name(&self) -> &'static str;
    /// The adapter's own version, recorded next to the name.
    fn version(&self) -> String;
    /// The task list for a source. Must be deterministic for the same input.
    fn tasks(&self, source: &AdapterSource) -> Result<Vec<Task>, AdapterError>;
}

/// The shipped adapter: reads rally-eval's own pinned manifest.
pub struct StubAdapter;

impl Adapter for StubAdapter {
    fn name(&self) -> &'static str {
        "stub"
    }

    fn version(&self) -> String {
        crate::VERSION.to_string()
    }

    fn tasks(&self, source: &AdapterSource) -> Result<Vec<Task>, AdapterError> {
        match source {
            AdapterSource::LocalManifest(path) => Ok(LoadedManifest::load(path)
                .map_err(|e| AdapterError::InvalidDataset(e.to_string()))?
                .manifest
                .tasks),
            AdapterSource::ExternalDataset(_) => Err(AdapterError::NotConfigured(
                "the stub adapter reads a local manifest only".into(),
            )),
        }
    }
}

/// Stub for Terminal-Bench (Harbor). It deliberately cannot read the dataset:
/// nothing is vendored and the mapping is not implemented yet.
pub struct TerminalBenchAdapter;

impl Adapter for TerminalBenchAdapter {
    fn name(&self) -> &'static str {
        "terminal-bench"
    }

    fn version(&self) -> String {
        "stub".into()
    }

    fn tasks(&self, source: &AdapterSource) -> Result<Vec<Task>, AdapterError> {
        match source {
            AdapterSource::ExternalDataset(path) if path.is_dir() => Err(AdapterError::NotConfigured(
                "mapping Harbor tasks is not implemented; the dataset is read from your disk, never vendored".into(),
            )),
            _ => Err(AdapterError::NotConfigured(
                "pass your Terminal-Bench (Harbor) dataset directory; none is vendored".into(),
            )),
        }
    }
}

/// Stub for SWE-bench. Predictions and the official verifier are the intended
/// integration; nothing is vendored.
pub struct SweBenchAdapter;

impl Adapter for SweBenchAdapter {
    fn name(&self) -> &'static str {
        "swe-bench"
    }

    fn version(&self) -> String {
        "stub".into()
    }

    fn tasks(&self, source: &AdapterSource) -> Result<Vec<Task>, AdapterError> {
        match source {
            AdapterSource::ExternalDataset(path) if path.is_dir() => Err(AdapterError::NotConfigured(
                "mapping SWE-bench instances is not implemented; the dataset is read from your disk, never vendored".into(),
            )),
            _ => Err(AdapterError::NotConfigured("pass your SWE-bench dataset directory; none is vendored".into())),
        }
    }
}

/// The contract every adapter must satisfy: a non-empty stable name, a
/// deterministic task list with unique safe ids, and tasks that validate.
pub fn check_contract(
    adapter: &dyn Adapter,
    source: &AdapterSource,
) -> Result<Vec<Task>, AdapterError> {
    if adapter.name().trim().is_empty() {
        return Err(AdapterError::InvalidDataset("adapter name is empty".into()));
    }
    if adapter.version().trim().is_empty() {
        return Err(AdapterError::InvalidDataset(
            "adapter version is empty".into(),
        ));
    }
    let first = adapter.tasks(source)?;
    let second = adapter.tasks(source)?;
    let ids = |tasks: &[Task]| tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
    if ids(&first) != ids(&second) {
        return Err(AdapterError::InvalidDataset(
            "task list is not deterministic for the same pin".into(),
        ));
    }
    let mut unique = std::collections::BTreeSet::new();
    for task in &first {
        if !unique.insert(task.id.clone()) {
            return Err(AdapterError::InvalidDataset(format!(
                "duplicate task id {:?}",
                task.id
            )));
        }
        task.validate()
            .map_err(|e| AdapterError::InvalidDataset(e.to_string()))?;
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_adapter_has_a_stable_name() {
        let adapters: Vec<Box<dyn Adapter>> = vec![
            Box::new(StubAdapter),
            Box::new(TerminalBenchAdapter),
            Box::new(SweBenchAdapter),
        ];
        let names: Vec<_> = adapters.iter().map(|a| a.name()).collect();
        assert_eq!(names, vec!["stub", "terminal-bench", "swe-bench"]);
        for adapter in &adapters {
            assert!(!adapter.version().is_empty());
        }
    }

    #[test]
    fn benchmark_stubs_refuse_without_vendoring_a_dataset() {
        let dir = crate::scratch::ScratchDir::create("rally-eval-adapter").unwrap();
        for adapter in [
            &TerminalBenchAdapter as &dyn Adapter,
            &SweBenchAdapter as &dyn Adapter,
        ] {
            let err = adapter
                .tasks(&AdapterSource::ExternalDataset(dir.path().to_path_buf()))
                .unwrap_err();
            assert!(err.to_string().contains("not implemented"), "{err}");
            assert!(err.to_string().contains("vendored"), "{err}");
            let err = adapter
                .tasks(&AdapterSource::LocalManifest(dir.path().join("nope.json")))
                .unwrap_err();
            assert!(err.to_string().contains("none is vendored"), "{err}");
        }
    }
}
