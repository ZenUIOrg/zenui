//! runtime `intent` 子模块：[`Intent`] 构造与只读访问器。

use super::*;

impl Intent {
    /// 用完整字段构造一个路由意图。
    ///
    /// 大多数调用方应使用下方的便捷构造器；需要同时指定来源、目标、载荷
    /// 与修饰键的宿主适配层使用本入口。
    pub const fn new(
        source: EventSource,
        target: EventTarget,
        payload: IntentPayload,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            source,
            target,
            payload,
            modifiers,
        }
    }

    /// 指针点击一个元素；路由时使用 closest-wins。
    pub const fn click(target: NodeId) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Click {
                position: None,
                button: None,
                click_count: 1,
                pointer_type: None,
            },
            Modifiers::new(false, false, false, false),
        )
    }

    /// 激活一个窗口；携带的 activation 在派发前校验。
    pub const fn activate_window(window: WindowCtx) -> Self {
        Self::new(
            EventSource::Window,
            EventTarget::Window(WindowTarget::new(
                window.runtime_id(),
                window.activation_id(),
            )),
            IntentPayload::Activate,
            Modifiers::new(false, false, false, false),
        )
    }

    /// 激活应用自身。
    ///
    /// 目标是不携带 activation 的 `App`；runtime 派发时只做空报告，应用级
    /// 激活由宿主按来源处理。它不会关闭、隐藏或重开任何窗口。
    pub const fn activate_app() -> Self {
        Self::new(
            EventSource::Window,
            EventTarget::App,
            IntentPayload::Activate,
            Modifiers::new(false, false, false, false),
        )
    }

    /// 带指针细节的点击；宿主在松开时构造，UIA 与测试使用默认细节。
    ///
    /// `pointer_type` 是产生这次点击的指针种类；宿主从指针序列读出它，
    /// 没有指针序列在后面的合成点击传 `None`。
    pub const fn click_detailed(
        target: NodeId,
        position: Option<zenui_view::Point>,
        button: Option<zenui_view::MouseButton>,
        click_count: u8,
        pointer_type: Option<zenui_view::PointerType>,
        modifiers: Modifiers,
    ) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Click {
                position,
                button,
                click_count,
                pointer_type,
            },
            modifiers,
        )
    }

    /// 一次节点上下文菜单；`position` 是逻辑指针位置，键盘调用为 `None`。
    ///
    /// 宿主选择节点菜单、窗口级回退或不开菜单时使用
    /// [`Runtime::dispatch_context_menu`](crate::Runtime::dispatch_context_menu)；
    /// 本构造器只路由事件并返回 `TurnReport`。
    pub const fn context_menu(target: NodeId, position: Option<zenui_view::Point>) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::ContextMenu { position },
            Modifiers::new(false, false, false, false),
        )
    }

    /// 带修饰键的节点上下文菜单；宿主从原生消息读取修饰键状态。
    pub const fn context_menu_with(
        target: NodeId,
        position: Option<zenui_view::Point>,
        modifiers: Modifiers,
    ) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::ContextMenu { position },
            modifiers,
        )
    }

    /// 指针按下；`caret` 是宿主从场景算出的字符偏移，runtime 不依赖 render。
    pub const fn press(target: NodeId, caret: Option<usize>) -> Self {
        Self::press_hinted(
            target,
            TextPressHint::with_caret(caret),
            Modifiers::new(false, false, false, false),
        )
    }

    /// 带多击选择提示与修饰键的指针按下（默认鼠标指针）。
    ///
    /// 宿主在按下时用已提交场景算出 caret、词区间与逻辑段落区间；`Shift`
    /// 在输入已聚焦时保留 anchor，形成 Shift+click 扩展。
    pub const fn press_hinted(target: NodeId, hint: TextPressHint, modifiers: Modifiers) -> Self {
        Self::press_with_pointer(
            target,
            hint,
            modifiers,
            Some(zenui_view::PointerType::Mouse),
        )
    }

    /// 带指针种类、多击选择提示与修饰键的指针按下。
    pub const fn press_with_pointer(
        target: NodeId,
        hint: TextPressHint,
        modifiers: Modifiers,
        pointer_type: Option<zenui_view::PointerType>,
    ) -> Self {
        Self::press_with_pointer_id(target, hint, modifiers, pointer_type, None)
    }

    /// 带指针身份、指针种类、多击选择提示与修饰键的指针按下；多指针并发时据此隔离按压/拖选归属。
    pub const fn press_with_pointer_id(
        target: NodeId,
        hint: TextPressHint,
        modifiers: Modifiers,
        pointer_type: Option<zenui_view::PointerType>,
        pointer_id: Option<u32>,
    ) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Press {
                hint,
                pointer_type,
                pointer_id,
            },
            modifiers,
        )
    }

    /// 一个节点 keydown；target 通常是焦点节点。
    pub const fn keydown(target: NodeId, key: Key, modifiers: Modifiers) -> Self {
        Self::keydown_with(target, key, Code::Other(0), modifiers, false)
    }

    /// 带物理键、修饰键与 repeat 状态的节点 keydown。
    pub const fn keydown_with(
        target: NodeId,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Self {
        Self::keydown_with_caret(target, key, code, modifiers, repeat, None)
    }

    /// 带宿主算好的视觉行导航目标的节点 keydown。
    ///
    /// `caret` 只由多行文本输入的 Home/End 与 Up/Down/PageUp/PageDown 默认
    /// 读取；其余键与单行编辑器忽略它。
    pub const fn keydown_with_caret(
        target: NodeId,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        caret: Option<usize>,
    ) -> Self {
        Self::keydown_with_hint(
            target,
            key,
            code,
            modifiers,
            repeat,
            TextKeyHint::new(caret, None),
        )
    }

    /// 带词移动目标与词删除区间的节点 keydown。
    ///
    /// `hint` 由宿主从已提交场景的分词语料算出；没有提示时词级操作退回
    /// 单个字素，单行与多行编辑器共享同一条默认路径。
    pub const fn keydown_with_hint(
        target: NodeId,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        hint: TextKeyHint,
    ) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Node(target),
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
                hint,
            },
            modifiers,
        )
    }

    /// 没有节点焦点时的窗口根 keydown。
    pub const fn keydown_window(window: WindowCtx, key: Key, modifiers: Modifiers) -> Self {
        Self::keydown_window_with(window, key, Code::Other(0), modifiers, false)
    }

    /// 带物理键、修饰键与 repeat 状态的窗口根 keydown。
    pub const fn keydown_window_with(
        window: WindowCtx,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Self {
        Self::keydown_window_with_caret(window, key, code, modifiers, repeat, None)
    }

    /// 带宿主算好的视觉行导航目标的窗口根 keydown。
    pub const fn keydown_window_with_caret(
        window: WindowCtx,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        caret: Option<usize>,
    ) -> Self {
        Self::keydown_window_with_hint(
            window,
            key,
            code,
            modifiers,
            repeat,
            TextKeyHint::new(caret, None),
        )
    }

    /// 带词移动目标与词删除区间的窗口根 keydown。
    pub const fn keydown_window_with_hint(
        window: WindowCtx,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        hint: TextKeyHint,
    ) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Window(WindowTarget::new(
                window.runtime_id(),
                window.activation_id(),
            )),
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
                hint,
            },
            modifiers,
        )
    }

    /// 一个节点 keyup；target 通常是焦点节点。
    pub const fn keyup(target: NodeId, key: Key, modifiers: Modifiers) -> Self {
        Self::keyup_with(target, key, Code::Other(0), modifiers)
    }

    /// 带物理键与修饰键的节点 keyup。
    pub const fn keyup_with(target: NodeId, key: Key, code: Code, modifiers: Modifiers) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Node(target),
            IntentPayload::KeyUp {
                key,
                code,
                modifiers,
            },
            modifiers,
        )
    }

    /// 窗口级 keyup（自动路由到当前焦点节点）。
    pub const fn keyup_window(window: WindowCtx, key: Key, modifiers: Modifiers) -> Self {
        Self::keyup_window_with(window, key, Code::Other(0), modifiers)
    }

    /// 带物理键与修饰键的窗口级 keyup。
    pub const fn keyup_window_with(
        window: WindowCtx,
        key: Key,
        code: Code,
        modifiers: Modifiers,
    ) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Window(WindowTarget::new(
                window.runtime_id(),
                window.activation_id(),
            )),
            IntentPayload::KeyUp {
                key,
                code,
                modifiers,
            },
            modifiers,
        )
    }

    /// 意图来源：指针、键盘、窗口或辅助功能。
    pub const fn source(self) -> EventSource {
        self.source
    }

    /// 意图目标：具体节点、窗口 activation 或应用自身。
    pub const fn target(self) -> EventTarget {
        self.target
    }

    /// 意图载荷；决定派发路径与默认动作。
    pub const fn payload(self) -> IntentPayload {
        self.payload
    }

    /// 构造意图时捕获的修饰键状态。
    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }
}
