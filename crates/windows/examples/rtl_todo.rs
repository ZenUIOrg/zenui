//! 可见的 RTL 场景：共享 Todo 组件树以从右到左的界面方向运行。
//!
//! Run with `cargo run -p zenui-windows --example rtl_todo --locked`.
//! gallery crate 尚未交付；本示例用与 `todo_host` 相同的组件树验证窗口级
//! 方向输入在真实宿主中的滚动条、行顺序与文本对齐。

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut runtime = zenui_runtime::Runtime::new();
    zenui_demo::open_todo_window(&mut runtime)?;
    zenui_demo::seed(&mut runtime)?;
    let config = zenui_windows::HostConfig::visible().with_direction(zenui_style::Direction::Rtl);
    let mut host = zenui_windows::Host::open(runtime, config)?;
    host.run()?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
