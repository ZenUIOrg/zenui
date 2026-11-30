//! 下游对 `RuntimeDiagnostic` 的穷尽匹配被 `#[non_exhaustive]` 拒绝。

use zenui::RuntimeDiagnostic;

fn describe(diagnostic: RuntimeDiagnostic) -> &'static str {
    match diagnostic {
        RuntimeDiagnostic::NonWindowedFor { .. } => "non-windowed For",
        RuntimeDiagnostic::StaleSource { .. } => "stale source",
        RuntimeDiagnostic::CleanupPanicked(_) => "cleanup panic",
        RuntimeDiagnostic::WindowRequestFailed(_) => "window request failed",
        RuntimeDiagnostic::CloseConfirmationNotShown { .. } => "confirmation not shown",
        RuntimeDiagnostic::MemoValueBinding { .. } => "memo value binding",
    }
}

fn main() {
    let _ = describe(RuntimeDiagnostic::StaleSource { slot: 0 });
}
