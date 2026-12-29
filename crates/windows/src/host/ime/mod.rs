//! IME 组合生命周期、候选窗定位与文本编辑桥。
//!
//! 负责 `WM_IME_*` 消息到运行时组合状态的翻译、OS 组合串的读取与取消
//! 通知，以及组合窗与候选窗的客户区定位。preedit 只存在于运行时快照；
//! 候选窗位置不进入快照，提交与取消都走运行时 reducer。

use super::*;

impl Host {
    /// `WM_IME_STARTCOMPOSITION`：在当前聚焦输入上开始组合。
    pub(super) fn ime_start(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        // 新一次组合会话开始时必须清空位置缓存，确保 IME 即使在同像素位置也会重新同步候选窗锚点。
        window.last_ime_point = None;
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let Some(node) = focused_editable_input(&snapshot) else {
            return Ok(());
        };
        if !is_composing(&snapshot, node) {
            let started = self.runtime.compose_start_node(node);
            let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
            window.reveal_requested |= reveal;
        }
        window.reveal_requested = true;
        window.paint_requested = true;
        Ok(())
    }

    /// `WM_IME_COMPOSITION`：结果串提交，组合串更新 preedit。
    pub(super) fn ime_composition(
        &mut self,
        window: &mut WindowHost,
        flags: LPARAM,
    ) -> Result<(), HostError> {
        let request = ime_request(flags.0 as u32);
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let Some(node) = focused_editable_input(&snapshot) else {
            return Ok(());
        };
        let commit = if request.commit {
            self.composition_string(window, GCS_RESULTSTR)?
        } else {
            None
        };
        let update = if request.update {
            self.composition_string(window, GCS_COMPSTR)?
        } else {
            None
        };
        self.apply_ime_composition(window, node, request, commit, update)?;
        window.reveal_requested = true;
        window.paint_requested = true;
        Ok(())
    }

    /// 把已取出的 IME 字符串应用到运行时；与 Win32 消息解耦以便测试。
    pub(super) fn apply_ime_composition(
        &mut self,
        window: &mut WindowHost,
        node: NodeId,
        request: ImeRequest,
        commit: Option<String>,
        update: Option<String>,
    ) -> Result<(), HostError> {
        let mut composing = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?
            .node(node)
            .and_then(SnapshotElement::edit)
            .is_some_and(|edit| edit.composition().is_some());

        if request.commit {
            window.last_ime_point = None;
            match commit {
                Some(text) => {
                    if !composing {
                        let started = self.runtime.compose_start_node(node);
                        let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
                        window.reveal_requested |= reveal;
                    }
                    let committed = self.runtime.compose_commit_node(node, &text);
                    let reveal = self.dispatch_report(Some(window.ctx.key()), committed)?;
                    window.reveal_requested |= reveal;
                }
                None if composing => {
                    let cancelled = self.runtime.compose_cancel_node(node);
                    let reveal = self.dispatch_report(Some(window.ctx.key()), cancelled)?;
                    window.reveal_requested |= reveal;
                }
                None => {}
            }
            composing = false;
        }
        if request.update {
            let text = update.unwrap_or_default();
            if !composing {
                let started = self.runtime.compose_start_node(node);
                let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
                window.reveal_requested |= reveal;
            }
            let updated = self.runtime.compose_update_node(node, &text);
            let reveal = self.dispatch_report(Some(window.ctx.key()), updated)?;
            window.reveal_requested |= reveal;
        }
        Ok(())
    }

    /// 取消未提交的组合；焦点丢失与 `WM_IME_ENDCOMPOSITION` 共用。
    pub(super) fn ime_cancel(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        window.last_ime_point = None;
        if self.cancel_compositions(window)? {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 取消所有仍在组合的输入并通知 OS IME；返回是否取消了组合。
    ///
    /// 扫描该窗口全部输入而不是只看焦点，焦点已在宿主内移走或输入被禁用时也能清理。
    pub(super) fn cancel_compositions(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<bool, HostError> {
        let composing = self.with_presentation(window, composing_nodes)?;
        let mut cancelled = false;
        for node in composing {
            match self.runtime.compose_cancel_node(node) {
                Ok(report) => {
                    self.surface_report(Some(window.ctx.key()), &report);
                    cancelled = true;
                }
                Err(error) => ignore_expected_dispatch::<()>(Err(error))?,
            }
        }
        if cancelled {
            self.notify_ime_cancel(window);
            window.last_ime_point = None;
            window.reveal_requested = true;
        }
        Ok(cancelled)
    }

    /// 运行时已无聚焦组合、OS IME 组合串仍在时丢弃 OS 组合串。
    ///
    /// 外部 reset（共享 Signal、worker 交付、文件对话框结果等）只在运行时取消
    /// preedit；OS IME 不知道这次取消，会继续接收按键，下一次 `COMPSTR` 把
    /// preedit 重新带回编辑器，候选确认时提交已取消的内容。正常组合路径里
    /// 两者同进同退，不会触碰 IME。
    pub(super) fn reconcile_ime_composition(
        &mut self,
        window: &mut WindowHost,
        runtime_composing: bool,
    ) {
        if !runtime_composing && self.os_composition_active(window) {
            self.notify_ime_cancel(window);
        }
    }

    pub(super) fn notify_ime_cancel(&mut self, window: &mut WindowHost) {
        #[cfg(test)]
        {
            window.ime_cancel_notifications += 1;
        }
        // 安全：HIMC 由 ImmGetContext 获取并与 HWND 配对释放。
        unsafe {
            let himc = ImmGetContext(window.hwnd());
            if !himc.0.is_null() {
                let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                let _ = ImmReleaseContext(window.hwnd(), himc);
            }
        }
    }

    /// 运行时里是否有聚焦输入仍在组合。
    pub(super) fn local_composition_active(&self, window: &WindowHost) -> Result<bool, HostError> {
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        Ok(focused_composition(&snapshot))
    }

    /// OS IME 当前是否仍有组合串；Escape 取消后部分 IME 直接清空它。
    pub(super) fn os_composition_active(&self, window: &WindowHost) -> bool {
        #[cfg(test)]
        if let Some(active) = window.os_composition {
            return active;
        }
        // 安全：himc 与 HWND 配对；只查询组合串长度，不读取缓冲。
        let himc = unsafe { ImmGetContext(window.hwnd()) };
        if himc.0.is_null() {
            return false;
        }
        let bytes = unsafe { ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0) };
        unsafe {
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
        bytes > 0
    }

    pub(super) fn composition_string(
        &self,
        window: &WindowHost,
        kind: IME_COMPOSITION_STRING,
    ) -> Result<Option<String>, HostError> {
        // 安全：himc 由 ImmGetContext 返回，读取的缓冲在调用期间有效。
        let himc = unsafe { ImmGetContext(window.hwnd()) };
        if himc.0.is_null() {
            return Ok(None);
        }
        let result: Result<Option<String>, HostError> = (|| {
            let bytes = unsafe { ImmGetCompositionStringW(himc, kind, None, 0) };
            if bytes <= 0 {
                return Ok(None);
            }
            let mut buffer = vec![0_u16; bytes as usize / 2];
            let written = unsafe {
                ImmGetCompositionStringW(himc, kind, Some(buffer.as_mut_ptr().cast()), bytes as u32)
            };
            if written <= 0 {
                return Ok(None);
            }
            buffer.truncate(written as usize / 2);
            String::from_utf16(&buffer).map(Some).map_err(|_| {
                HostError::Window(String::from("IME composition was not valid UTF-16"))
            })
        })();
        // 安全：himc 与获取它的 HWND 配对释放。
        unsafe {
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
        result
    }

    /// 把组合位置告诉 IME，并用 preedit 起点定位候选窗口。
    ///
    /// 系统组合窗口本身被 `WM_IME_STARTCOMPOSITION` 的窗口过程分支抑制；这里的
    /// `COMPOSITIONFORM` 仍参与候选窗定位。两个结构的坐标相对窗口左上角，不是屏幕坐标。
    /// 组合起点 caret 离开视口时把两个窗口移出工作区，隐藏候选窗；锚点未变化时跳过系统调用。
    pub(super) fn position_ime(&self, window: &mut WindowHost, snapshot: &PresentationSnapshot) {
        let Some(node) = focused_editable_input(snapshot) else {
            window.last_ime_point = None;
            return;
        };
        if !is_composing(snapshot, node) {
            window.last_ime_point = None;
            return;
        }
        let Some(scene) = &window.scene else {
            return;
        };
        // 候选窗锚在 preedit 起点，而不是 caret（preedit 末尾）。
        let composition_start = snapshot
            .node(node)
            .and_then(SnapshotElement::edit)
            .and_then(|edit| edit.composition())
            .map(|(start, _)| start);
        let caret = composition_start
            .and_then(|start| scene.caret_visual_bounds_at(node, start))
            .or_else(|| scene.caret_visual_bounds(node));
        let point = caret
            .and_then(|caret| ime_candidate_point(scene.viewport(), caret))
            .unwrap_or(HIDDEN_IME_POINT);
        if window.last_ime_point == Some(point) {
            return;
        }
        // 安全：HIMC 由 ImmGetContext 获取；两个结构都是本地值。仅在系统真正应用成功后才缓存锚点，
        // 避免 HIMC 瞬时为空或设置失败时永久跳过后续重定位。
        let applied = unsafe {
            let himc = ImmGetContext(window.hwnd());
            if himc.0.is_null() {
                false
            } else {
                let composition = COMPOSITIONFORM {
                    dwStyle: CFS_POINT,
                    ptCurrentPos: point,
                    rcArea: RECT::default(),
                };
                let candidate = CANDIDATEFORM {
                    dwIndex: 0,
                    dwStyle: CFS_CANDIDATEPOS,
                    ptCurrentPos: point,
                    rcArea: RECT::default(),
                };
                let comp_ok = ImmSetCompositionWindow(himc, &composition).as_bool();
                let cand_ok = ImmSetCandidateWindow(himc, &candidate).as_bool();
                let _ = ImmReleaseContext(window.hwnd(), himc);
                comp_ok && cand_ok
            }
        };
        window.last_ime_point = applied.then_some(point);
    }
}

/// 一条 `WM_IME_COMPOSITION` 同时可能带结果串与新组合串。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ImeRequest {
    pub(super) commit: bool,
    pub(super) update: bool,
}

pub(super) fn ime_request(flags: u32) -> ImeRequest {
    ImeRequest {
        commit: flags & GCS_RESULTSTR.0 != 0,
        update: flags & GCS_COMPSTR.0 != 0,
    }
}

/// 当前聚焦的未禁用文本输入（含 `read-only`，供复制、全选、词/行导航与快捷键遮蔽使用）。
pub(super) fn focused_input(snapshot: &PresentationSnapshot) -> Option<NodeId> {
    snapshot
        .focus()
        .and_then(|node| snapshot.node(node))
        .filter(|element| element.tag() == "text-input" && !element.disabled())
        .map(SnapshotElement::id)
}

/// 当前聚焦且可编辑的文本输入（排除禁用与 `read-only`，仅用于 IME 组合与插入光标闪烁）。
pub(super) fn focused_editable_input(snapshot: &PresentationSnapshot) -> Option<NodeId> {
    let node = focused_input(snapshot)?;
    let element = snapshot.node(node)?;
    (!element.read_only()).then_some(node)
}

/// 当前需要闪烁插入光标的聚焦节点：聚焦 ∧ 可编辑（非禁用、非只读） ∧ 非 IME 组合 ∧ 选区折叠。
pub(super) fn focused_caret_blinkable(snapshot: &PresentationSnapshot) -> Option<NodeId> {
    let node = focused_editable_input(snapshot)?;
    let element = snapshot.node(node)?;
    if let Some(edit) = element.edit()
        && (edit.composition().is_some() || edit.has_non_empty_selection())
    {
        return None;
    }
    Some(node)
}

pub(super) fn is_composing(snapshot: &PresentationSnapshot, node: NodeId) -> bool {
    snapshot
        .node(node)
        .and_then(SnapshotElement::edit)
        .is_some_and(|edit| edit.composition().is_some())
}

/// 聚焦输入是否仍在组合；没有聚焦输入时视为未组合。
pub(super) fn focused_composition(snapshot: &PresentationSnapshot) -> bool {
    focused_input(snapshot).is_some_and(|node| is_composing(snapshot, node))
}

/// 任意文本输入是否仍在组合；焦点移动不会结束组合。
pub(super) fn any_composition(snapshot: &PresentationSnapshot) -> bool {
    snapshot.elements().any(|element| {
        element.tag() == "text-input"
            && element
                .edit()
                .is_some_and(|edit| edit.composition().is_some())
    })
}

/// 快照里所有仍在组合的文本输入。
pub(super) fn composing_nodes(snapshot: &PresentationSnapshot) -> Vec<NodeId> {
    snapshot
        .elements()
        .filter(|element| element.tag() == "text-input")
        .filter(|element| {
            element
                .edit()
                .is_some_and(|edit| edit.composition().is_some())
        })
        .map(SnapshotElement::id)
        .collect()
}

/// 隐藏候选窗的锚点：远离所有显示器工作区。
pub(super) const HIDDEN_IME_POINT: POINT = POINT {
    x: -32_000,
    y: -32_000,
};

/// 组合窗与候选窗的客户区物理锚点；`None` 表示组合起点 caret 已完全离开视口。
///
/// 锚点取 caret 左上角并 clamp 进客户区：部分越界的 caret 仍把候选窗留在窗口内，
/// 完全离开视口时调用方隐藏候选窗，而不是沿用上一次场景的锚点（ADR-0010）。
pub(super) fn ime_candidate_point(viewport: Viewport, caret: Rect) -> Option<POINT> {
    if caret.right() <= 0.0
        || caret.bottom() <= 0.0
        || caret.x >= viewport.width()
        || caret.y >= viewport.height()
    {
        return None;
    }
    let scale = viewport.scale();
    Some(POINT {
        x: (caret.x * scale)
            .round()
            .clamp(0.0, viewport.width() * scale) as i32,
        y: (caret.y * scale)
            .round()
            .clamp(0.0, viewport.height() * scale) as i32,
    })
}
