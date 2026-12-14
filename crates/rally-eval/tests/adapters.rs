//! Adapter contract tests: any adapter must be deterministic, unique and
//! valid, and the benchmark stubs must refuse rather than vendor a dataset.

use std::collections::BTreeSet;
use std::path::PathBuf;

use rally_eval::adapters::{
    Adapter, AdapterSource, StubAdapter, SweBenchAdapter, TerminalBenchAdapter, check_contract,
};
use rally_eval::manifest::TaskMode;

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets/tiny/manifest.json")
}

#[test]
fn stub_adapter_satisfies_the_contract_deterministically() {
    let source = AdapterSource::LocalManifest(manifest());
    let first = check_contract(&StubAdapter, &source).unwrap();
    let second = check_contract(&StubAdapter, &source).unwrap();
    let ids = |tasks: &[rally_eval::manifest::Task]| {
        tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&first),
        ids(&second),
        "the task list must not depend on call order or time"
    );
    assert!(
        first.len() >= 9,
        "the tiny dataset keeps at least the nine required categories, got {}",
        first.len()
    );
}

#[test]
fn the_tiny_dataset_covers_all_nine_categories() {
    let tasks = check_contract(&StubAdapter, &AdapterSource::LocalManifest(manifest())).unwrap();
    let categories: BTreeSet<String> = tasks.iter().map(|t| t.category.to_string()).collect();
    assert_eq!(categories.len(), 9, "{categories:?}");
    assert!(categories.contains("repository_exploration"));
    assert!(categories.contains("retry_provider_failure_handling"));
}

#[test]
fn both_modes_are_exercised_and_mocked_tasks_have_scripts() {
    let tasks = check_contract(&StubAdapter, &AdapterSource::LocalManifest(manifest())).unwrap();
    assert!(tasks.iter().any(|t| t.supports(TaskMode::Mocked)));
    assert!(tasks.iter().any(|t| t.supports(TaskMode::Live)));
    for task in tasks.iter().filter(|t| t.supports(TaskMode::Mocked)) {
        assert!(
            task.mock_script.as_ref().is_some_and(|s| s.is_file()),
            "{} needs a mock script",
            task.id
        );
    }
}

#[test]
fn benchmark_stubs_refuse_without_vendoring() {
    let dir = rally_eval::scratch::ScratchDir::create("rally-eval-adapter-test").unwrap();
    for adapter in [
        &TerminalBenchAdapter as &dyn Adapter,
        &SweBenchAdapter as &dyn Adapter,
    ] {
        let err = adapter
            .tasks(&AdapterSource::ExternalDataset(dir.path().to_path_buf()))
            .unwrap_err();
        assert!(err.to_string().contains("not implemented"), "{err}");
    }
}
