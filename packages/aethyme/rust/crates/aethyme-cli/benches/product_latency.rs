use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use tempfile::TempDir;

#[path = "product_latency/inputs.rs"]
mod inputs;
#[path = "product_latency/playground.rs"]
mod playground;
#[path = "product_latency/playground_graph.rs"]
mod playground_graph;
use inputs::{binary_env, copy_tree, fixture_root};

struct Playground {
    _temp: TempDir,
    root: PathBuf,
    home: PathBuf,
}

fn bench_product_latency(criterion: &mut Criterion) {
    let aethyme = binary_env("AETHYME_BENCH_BIN");
    let graph_index = binary_env("AETHYME_GRAPH_INDEX_BENCH_BIN");
    let fixture = fixture_root();

    let mut group = criterion.benchmark_group("product_latency");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(10));
    group.warm_up_time(Duration::from_secs(2));

    group.bench_function("explore_cold_process", |bencher| {
        bencher.iter_batched(
            || {
                let playground = Playground::new(&fixture);
                playground.prepare_graph(&aethyme);
                playground
            },
            |playground| black_box(playground.explore(&aethyme).stdout.len()),
            BatchSize::PerIteration,
        );
    });

    let warm_playground = Playground::new(&fixture);
    warm_playground.prepare_graph(&aethyme);
    black_box(warm_playground.explore(&aethyme));
    group.bench_function("explore_warm_store", |bencher| {
        bencher.iter(|| black_box(warm_playground.explore(&aethyme).stdout.len()));
    });

    let verify_playground = Playground::new(&fixture);
    verify_playground.prepare_graph(&aethyme);
    let answer = verify_playground.explore(&aethyme);
    let answer_path = verify_playground.root.join("explore-answer.json");
    fs::write(&answer_path, answer.stdout).expect("write Explore answer fixture");
    let verify_args = vec![
        OsString::from("verify-targets"),
        OsString::from("--from"),
        answer_path.as_os_str().to_owned(),
        OsString::from("--repo"),
        verify_playground.root.as_os_str().to_owned(),
        OsString::from("--max-targets"),
        OsString::from("2"),
        OsString::from("--max-lines"),
        OsString::from("80"),
    ];
    group.bench_function("verify_targets", |bencher| {
        bencher.iter(|| {
            black_box(
                verify_playground
                    .command(&aethyme, &verify_args)
                    .stdout
                    .len(),
            )
        });
    });

    group.bench_function("graph_index", |bencher| {
        bencher.iter_batched(
            || Playground::new(&fixture),
            |playground| {
                let args = vec![
                    OsString::from("--repo-root"),
                    playground.root.as_os_str().to_owned(),
                    OsString::from("--repo-name"),
                    OsString::from("playground/performance"),
                    OsString::from("--engine-version"),
                    OsString::from(env!("CARGO_PKG_VERSION")),
                ];
                black_box(playground.command(&graph_index, &args).stdout.len())
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_product_latency);
criterion_main!(benches);
