//! The pinned dataset manifest: what a run is allowed to vary, and what must
//! stay fixed for two runs to be comparable.
//!
//! A manifest is JSON. Every relative path resolves against the manifest
//! file's own directory, except a task's `mock_script`, which is relative to
//! that task's fixture directory. A dataset can therefore be moved as a unit.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: u32 = 1;

/// Where a task may run. `mocked` is deterministic and offline; `live` makes
/// real model calls and needs the live gate plus a budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskMode {
    Mocked,
    Live,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    RepositoryExploration,
    SmallCodeModification,
    MultiFileImplementation,
    DebuggingTestRepair,
    IndependentCodeReview,
    LongContextExecution,
    SessionRecovery,
    MultiAgentCollaboration,
    RetryProviderFailureHandling,
}

impl std::fmt::Display for Category {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Category::RepositoryExploration => "repository_exploration",
            Category::SmallCodeModification => "small_code_modification",
            Category::MultiFileImplementation => "multi_file_implementation",
            Category::DebuggingTestRepair => "debugging_test_repair",
            Category::IndependentCodeReview => "independent_code_review",
            Category::LongContextExecution => "long_context_execution",
            Category::SessionRecovery => "session_recovery",
            Category::MultiAgentCollaboration => "multi_agent_collaboration",
            Category::RetryProviderFailureHandling => "retry_provider_failure_handling",
        };
        f.write_str(name)
    }
}

/// The outcome the task is designed to produce. A run whose verifier disagrees
/// with this is a harness finding, not a silent pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expected {
    Pass,
    Fail,
    Timeout,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub dataset: DatasetPin,
    #[serde(default)]
    pub rally: RallyPin,
    pub model: ModelPin,
    #[serde(default)]
    pub tool_permissions: ToolPermissions,
    #[serde(default)]
    pub budget: BudgetConfig,
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetPin {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RallyPin {
    /// The rally checkout whose commit is recorded. Relative to the manifest.
    #[serde(default)]
    pub repo: Option<PathBuf>,
    /// The rally binary to drive. Relative to the manifest; `RALLY_BIN` or
    /// `--rally-bin` override it.
    #[serde(default = "default_binary")]
    pub binary: PathBuf,
    /// Extra arguments appended to every `rally run` invocation.
    #[serde(default)]
    pub extra_args: Vec<String>,
}

fn default_binary() -> PathBuf {
    PathBuf::from("target/debug/rally")
}

impl Default for RallyPin {
    fn default() -> Self {
        Self {
            repo: None,
            binary: default_binary(),
            extra_args: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelLimit {
    #[serde(default = "default_context_limit")]
    pub context: u64,
    #[serde(default = "default_output_limit")]
    pub output: u64,
}

fn default_context_limit() -> u64 {
    100_000
}
fn default_output_limit() -> u64 {
    4_096
}

impl Default for ModelLimit {
    fn default() -> Self {
        Self {
            context: default_context_limit(),
            output: default_output_limit(),
        }
    }
}

/// Optional USD-per-million-token prices used only for the framework's own
/// *estimate*. rally's recorded cost is never replaced by this. The type and
/// its rules live in [`crate::pricing`]; it is re-exported here because the
/// manifest is where a dataset declares it.
pub use crate::pricing::Pricing;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelPin {
    pub provider_id: String,
    pub model_id: String,
    #[serde(default)]
    pub variant: Option<String>,
    #[serde(default)]
    pub limit: ModelLimit,
    /// Recorded verbatim in the result (temperature, reasoning effort, …).
    #[serde(default)]
    pub parameters: serde_json::Value,
    #[serde(default)]
    pub pricing: Option<Pricing>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolPermissions {
    /// `--auto`: approve what is not explicitly denied. Recorded per run.
    #[serde(default = "default_true")]
    pub auto: bool,
    #[serde(default)]
    pub agent: Option<String>,
    /// Informational: the tools the fixture is expected to use. It does not
    /// restrict tools; it is recorded so a result can be compared with what
    /// actually ran.
    #[serde(default)]
    pub expected_tools: Option<Vec<String>>,
}

fn default_true() -> bool {
    true
}

impl Default for ToolPermissions {
    fn default() -> Self {
        Self {
            auto: true,
            agent: None,
            expected_tools: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BudgetConfig {
    #[serde(default)]
    pub per_task_timeout_s: Option<u64>,
    #[serde(default)]
    pub max_total_wall_clock_s: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invocation {
    /// The user message sent to `rally run`.
    pub message: String,
    /// Extra `rally run` flags, e.g. `["--continue"]`. The placeholder
    /// `{session}` is replaced with the first session id seen in this task.
    #[serde(default)]
    pub extra_args: Vec<String>,
    #[serde(default)]
    pub timeout_s: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub category: Category,
    pub task_text: String,
    /// Directory holding `repo/` (copied into the workspace), the verifier and
    /// the mock script. Resolved against the manifest directory.
    pub fixture: PathBuf,
    #[serde(default = "default_verify")]
    pub verify: String,
    #[serde(default)]
    pub timeout_s: Option<u64>,
    pub expected: Expected,
    pub modes: Vec<TaskMode>,
    #[serde(default)]
    pub mock_script: Option<PathBuf>,
    /// Files relative to `repo/` that the task must not modify. They are
    /// hashed before the run; if the agent changed one, the pristine version
    /// is restored into the grading copy and the task fails regardless of the
    /// verifier's exit code.
    #[serde(default)]
    pub protected: Vec<String>,
    /// Optional SHA-256 of the whole fixture directory (repo, task.md,
    /// verifier, mock script). When pinned, a changed fixture refuses the
    /// dataset instead of quietly becoming the new "original".
    #[serde(default)]
    pub fixture_sha256: Option<String>,
    pub invocations: Vec<Invocation>,
}

fn default_verify() -> String {
    "verify.sh".into()
}

impl Task {
    pub fn supports(&self, mode: TaskMode) -> bool {
        self.modes.contains(&mode)
    }

    pub fn timeout(&self, default: u64) -> u64 {
        self.timeout_s.unwrap_or(default)
    }

    /// The fixture directory copied into the workspace.
    pub fn repo_dir(&self) -> PathBuf {
        self.fixture.join("repo")
    }

    pub fn verify_path(&self) -> PathBuf {
        self.fixture.join(&self.verify)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if self.id.is_empty() {
            bail!("a task has an empty id");
        }
        if !self
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            bail!(
                "task id {:?} must be ascii alphanumeric, '-' or '_' (it becomes a directory name)",
                self.id
            );
        }
        if self.task_text.trim().is_empty() {
            bail!("task {} has empty task_text", self.id);
        }
        if !self.fixture.is_dir() {
            bail!(
                "task {} fixture {} is not a directory",
                self.id,
                self.fixture.display()
            );
        }
        if !self.repo_dir().is_dir() {
            bail!(
                "task {} fixture has no repo/ directory ({})",
                self.id,
                self.repo_dir().display()
            );
        }
        let verify = Path::new(&self.verify);
        if verify.is_absolute()
            || verify
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            bail!("task {} verify path must stay inside the fixture", self.id);
        }
        if !self.verify_path().is_file() {
            bail!(
                "task {} verifier {} is missing",
                self.id,
                self.verify_path().display()
            );
        }
        for path in &self.protected {
            let protected = Path::new(path);
            if protected.is_absolute()
                || protected
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                bail!(
                    "task {} protected path {:?} must be relative to repo/",
                    self.id,
                    path
                );
            }
            if !self.repo_dir().join(protected).is_file() {
                bail!(
                    "task {} protected file {} does not exist in the fixture",
                    self.id,
                    self.repo_dir().join(protected).display()
                );
            }
        }
        if let Some(pinned) = &self.fixture_sha256 {
            let actual = crate::scratch::hash_dir(&self.fixture)?;
            if &actual != pinned {
                bail!(
                    "task {} fixture hash mismatch: manifest pins {pinned}, fixture is {actual}",
                    self.id
                );
            }
        }
        if self.invocations.is_empty() {
            bail!("task {} has no invocations", self.id);
        }
        for (i, inv) in self.invocations.iter().enumerate() {
            if inv.message.trim().is_empty() {
                bail!("task {} invocation {i} has an empty message", self.id);
            }
            if inv.timeout_s == Some(0) {
                bail!("task {} invocation {i} has a zero timeout", self.id);
            }
        }
        if self.modes.is_empty() {
            bail!("task {} declares no modes", self.id);
        }
        if self.modes.contains(&TaskMode::Mocked) {
            let script = self
                .mock_script
                .as_ref()
                .with_context(|| format!("task {} runs mocked but has no mock_script", self.id))?;
            if !script.is_file() {
                bail!(
                    "task {} mock script {} is missing",
                    self.id,
                    script.display()
                );
            }
        }
        if self.timeout_s == Some(0) {
            bail!("task {} has a zero timeout", self.id);
        }
        Ok(())
    }
}

impl Manifest {
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            bail!(
                "unsupported manifest schema_version {} (expected {SCHEMA_VERSION})",
                self.schema_version
            );
        }
        if self.dataset.name.trim().is_empty() || self.dataset.version.trim().is_empty() {
            bail!("dataset name and version are required");
        }
        if self.model.provider_id.trim().is_empty() || self.model.model_id.trim().is_empty() {
            bail!("model.provider_id and model.model_id are required");
        }
        if self.model.limit.output > self.model.limit.context {
            bail!(
                "model.limit.output ({}) must not exceed model.limit.context ({})",
                self.model.limit.output,
                self.model.limit.context
            );
        }
        if let Some(pricing) = &self.model.pricing {
            pricing.validate()?;
        }
        if self.tasks.is_empty() {
            bail!("the manifest has no tasks");
        }
        let mut seen = BTreeSet::new();
        for task in &self.tasks {
            if !seen.insert(task.id.clone()) {
                bail!("duplicate task id {:?}", task.id);
            }
            task.validate()?;
        }
        Ok(())
    }
}

/// A manifest read from disk, with its origin and digest.
#[derive(Debug, Clone)]
pub struct LoadedManifest {
    pub manifest: Manifest,
    pub path: PathBuf,
    pub sha256: String,
}

impl LoadedManifest {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("reading manifest {}", path.display()))?;
        let sha256 = hex::encode(Sha256::digest(&bytes));
        let mut manifest: Manifest = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing manifest {}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        manifest.resolve_paths(dir);
        Ok(Self {
            manifest,
            path: path.to_path_buf(),
            sha256,
        })
    }
}

impl Manifest {
    fn resolve_paths(&mut self, dir: &Path) {
        if let Some(repo) = self.rally.repo.clone() {
            self.rally.repo = Some(resolve(dir, &repo));
        }
        let binary = self.rally.binary.clone();
        self.rally.binary = resolve(dir, &binary);
        for task in &mut self.tasks {
            task.fixture = resolve(dir, &task.fixture);
            if let Some(script) = task.mock_script.clone() {
                task.mock_script = Some(if script.is_absolute() {
                    script
                } else {
                    task.fixture.join(script)
                });
            }
        }
    }
}

fn resolve(dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_json() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "dataset": {"name": "t", "version": "1"},
            "model": {"provider_id": "p", "model_id": "m"},
            "tasks": [{
                "id": "task-1",
                "category": "repository_exploration",
                "task_text": "find it",
                "fixture": "../../fixtures/task-1",
                "expected": "pass",
                "modes": ["mocked"],
                "mock_script": "mock.json",
                "invocations": [{"message": "go"}]
            }]
        })
    }

    #[test]
    fn resolves_relative_paths_against_the_manifest_dir() {
        let dir = crate::scratch::ScratchDir::create("rally-eval-manifest").unwrap();
        let dataset = dir.path().join("datasets/tiny");
        std::fs::create_dir_all(dataset.join("../../fixtures/task-1/repo")).unwrap();
        std::fs::write(dataset.join("../../fixtures/task-1/verify.sh"), "true").unwrap();
        std::fs::write(dataset.join("../../fixtures/task-1/mock.json"), "{}").unwrap();
        let path = dataset.join("manifest.json");
        std::fs::write(&path, manifest_json().to_string()).unwrap();

        let loaded = LoadedManifest::load(&path).unwrap();
        assert_eq!(
            loaded.manifest.tasks[0].fixture,
            dataset.join("../../fixtures/task-1")
        );
        let expected_script = dataset.join("../../fixtures/task-1/mock.json");
        assert_eq!(
            loaded.manifest.tasks[0].mock_script.as_deref(),
            Some(expected_script.as_path())
        );
        assert_eq!(loaded.sha256.len(), 64);
        loaded.manifest.validate().unwrap();
    }

    #[test]
    fn rejects_duplicate_ids_and_unsafe_ids() {
        let dir = crate::scratch::ScratchDir::create("rally-eval-manifest").unwrap();
        let fixture = dir.path().join("fixtures/task-1");
        std::fs::create_dir_all(fixture.join("repo")).unwrap();
        std::fs::write(fixture.join("verify.sh"), "true").unwrap();
        std::fs::write(fixture.join("mock.json"), "{}").unwrap();

        let mut json = manifest_json();
        json["tasks"][0]["fixture"] = serde_json::json!(fixture.to_string_lossy());
        json["tasks"][0]["mock_script"] =
            serde_json::json!(fixture.join("mock.json").to_string_lossy());
        let path = dir.path().join("manifest.json");
        std::fs::write(&path, json.to_string()).unwrap();
        LoadedManifest::load(&path)
            .unwrap()
            .manifest
            .validate()
            .unwrap();

        let mut duplicate = json.clone();
        let second = duplicate["tasks"][0].clone();
        duplicate["tasks"].as_array_mut().unwrap().push(second);
        std::fs::write(&path, duplicate.to_string()).unwrap();
        let err = LoadedManifest::load(&path)
            .unwrap()
            .manifest
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate task id"), "{err}");

        let mut unsafe_id = json.clone();
        unsafe_id["tasks"][0]["id"] = serde_json::json!("../escape");
        std::fs::write(&path, unsafe_id.to_string()).unwrap();
        let err = LoadedManifest::load(&path)
            .unwrap()
            .manifest
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("directory name"), "{err}");
    }

    #[test]
    fn rejects_a_mocked_task_without_a_mock_script() {
        let dir = crate::scratch::ScratchDir::create("rally-eval-manifest").unwrap();
        let fixture = dir.path().join("fixtures/task-1");
        std::fs::create_dir_all(fixture.join("repo")).unwrap();
        std::fs::write(fixture.join("verify.sh"), "true").unwrap();
        let mut json = manifest_json();
        json["tasks"][0]["fixture"] = serde_json::json!(fixture.to_string_lossy());
        json["tasks"][0]["mock_script"] = serde_json::json!(null);
        let path = dir.path().join("manifest.json");
        std::fs::write(&path, json.to_string()).unwrap();
        let err = LoadedManifest::load(&path)
            .unwrap()
            .manifest
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("no mock_script"), "{err}");
    }
}
