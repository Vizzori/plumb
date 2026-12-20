//! plumb's acceptance suite: the scenarios `loam gherkin FEAT-1 --service plumb` generated into
//! tests/features/loam/, run with the step definitions in `steps/`.
//!
//! `PLUMB_TEST_LEVEL` picks the level to run (integration, contract, unit or model; default
//! integration) and tests/levels.toml says which scenarios belong to it. The cucumber JSON report
//! goes to `PLUMB_TEST_REPORT` (default target/acceptance/<level>.json), the answer sheet for
//! `loam verify FEAT-1 --service plumb --results <report>`.

mod change;
mod levels;
mod model_script;
mod steps;
mod world;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::OnceLock;

use cucumber::{World, WriterExt, writer};
use levels::Level;
use world::PlumbWorld;

static LEVEL: OnceLock<Level> = OnceLock::new();

#[tokio::main]
async fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let level_name = std::env::var("PLUMB_TEST_LEVEL").unwrap_or_else(|_| "integration".into());
    let level = Level::parse(&level_name).unwrap_or_else(|| {
        panic!("PLUMB_TEST_LEVEL={level_name}: use integration, contract, unit or model")
    });
    LEVEL.set(level).expect("level set once");

    let features = root.join("tests/features/loam");
    let map = levels::load(&root.join("tests/levels.toml"), &features);
    let selected: BTreeSet<String> = map
        .values()
        .filter(|e| e.level == level)
        .map(|e| e.digest.clone())
        .collect();

    let report = std::env::var("PLUMB_TEST_REPORT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join(format!("target/acceptance/{level_name}.json")));
    if let Some(dir) = report.parent() {
        std::fs::create_dir_all(dir).expect("report directory");
    }
    let report_file = std::fs::File::create(&report).expect("report file");
    let concurrency = std::env::var("PLUMB_TEST_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);

    PlumbWorld::cucumber()
        .max_concurrent_scenarios(concurrency)
        .fail_on_skipped()
        .before(|_, _, _, world| {
            Box::pin(async move {
                world.level = *LEVEL.get().expect("level");
            })
        })
        .after(|_, _, _, _, world| {
            Box::pin(async move {
                if let Some(world) = world {
                    world.teardown().await;
                }
            })
        })
        .with_writer(
            writer::Basic::stdout()
                .summarized()
                .tee::<PlumbWorld, _>(writer::Json::for_tee(report_file))
                .normalized(),
        )
        .filter_run_and_exit(features, move |_, _, scenario| {
            scenario
                .tags
                .iter()
                .filter_map(|t| t.strip_prefix("loam-digest-"))
                .any(|d| selected.contains(d))
        })
        .await;
}
