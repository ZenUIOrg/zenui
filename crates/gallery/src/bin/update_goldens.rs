//! 黄金文件更新入口。
//!
//! 用当前 headless 场景重写 `crates/gallery/goldens/*.golden`，并删除不再对应
//! 任何页面的孤儿文件。测试本身从不写仓库；更新只经这个显式命令发生。

fn main() {
    match zenui_gallery::golden::update_workspace() {
        Ok(report) => {
            println!(
                "updated {} golden file(s), {} bytes, largest {} bytes",
                report.written, report.bytes, report.max_file_bytes
            );
            for removed in &report.removed {
                println!("removed orphan {removed}");
            }
        }
        Err(error) => {
            eprintln!("update-goldens: {error}");
            std::process::exit(1);
        }
    }
}
