//! `zenui-perf` 的测试目标：固定负载清单与门禁入口的冒烟。
//!
//! release 时间/内存门禁由 `perf` workflow 执行；这里只验证调试构建也能
//! 列出负载且不触发 release-only 检查，避免测试目标复制门禁逻辑。

use std::path::Path;
use std::process::Command;

#[test]
fn the_workload_list_is_available_from_a_debug_build() {
    let output = Command::new(env!("CARGO_BIN_EXE_zenui-perf"))
        .arg("list")
        .output()
        .expect("run zenui-perf list");
    assert!(
        output.status.success(),
        "zenui-perf list failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("list output is utf-8");
    let names: Vec<&str> = stdout.lines().collect();
    assert!(names.contains(&"intent_noop"), "{names:?}");
    assert!(names.contains(&"tree_2k"), "{names:?}");
    assert!(names.contains(&"data_grid_10k_20col"), "{names:?}");
    assert!(names.contains(&"hover_1k"), "{names:?}");
    assert!(names.contains(&"resize_60f"), "{names:?}");
    assert!(names.contains(&"spinner_tier1c_60f"), "{names:?}");
    assert!(names.contains(&"memory_soak"), "{names:?}");
}

#[test]
fn every_registered_workload_has_a_committed_baseline() {
    let output = Command::new(env!("CARGO_BIN_EXE_zenui-perf"))
        .arg("list")
        .output()
        .expect("run zenui-perf list");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("list output is utf-8");
    let baseline_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/baselines");
    for name in stdout.lines() {
        let path = baseline_dir.join(format!("{name}.json"));
        assert!(
            path.is_file(),
            "workload {name:?} has no committed baseline at {}",
            path.display()
        );
    }
}
