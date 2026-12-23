//! UIA COM provider 与属性/模式投影。

use std::mem::ManuallyDrop;
use std::sync::{Arc, Weak};

use windows::Win32::Foundation::{
    E_INVALIDARG, E_OUTOFMEMORY, HWND, POINT, VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{
    InitVariantFromDoubleArray, VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL,
    VT_BSTR, VT_I4, VT_R8,
};
use windows::Win32::UI::Accessibility::{
    ExpandCollapseState_Collapsed, ExpandCollapseState_Expanded, IInvokeProvider,
    IInvokeProvider_Impl, IRawElementProviderFragment, IRawElementProviderFragment_Impl,
    IRawElementProviderFragmentRoot, IRawElementProviderFragmentRoot_Impl,
    IRawElementProviderSimple, IRawElementProviderSimple_Impl, IScrollItemProvider,
    IScrollItemProvider_Impl, IToggleProvider, IToggleProvider_Impl, IValueProvider,
    IValueProvider_Impl, NavigateDirection, NavigateDirection_FirstChild,
    NavigateDirection_LastChild, NavigateDirection_NextSibling, NavigateDirection_Parent,
    NavigateDirection_PreviousSibling, OrientationType_Horizontal, OrientationType_Vertical,
    ProviderOptions, ProviderOptions_ServerSideProvider, RowOrColumnMajor_RowMajor, ToggleState,
    ToggleState_Indeterminate, ToggleState_Off, ToggleState_On, UIA_AcceleratorKeyPropertyId,
    UIA_AccessKeyPropertyId, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ClassNamePropertyId,
    UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_CustomControlTypeId,
    UIA_DataGridControlTypeId, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId,
    UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION, UIA_E_NOTSUPPORTED, UIA_EditControlTypeId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_ExpandCollapsePatternId,
    UIA_FrameworkIdPropertyId, UIA_GridColumnCountPropertyId, UIA_GridItemColumnPropertyId,
    UIA_GridItemColumnSpanPropertyId, UIA_GridItemPatternId, UIA_GridItemRowPropertyId,
    UIA_GridItemRowSpanPropertyId, UIA_GridPatternId, UIA_GridRowCountPropertyId,
    UIA_GroupControlTypeId, UIA_HasKeyboardFocusPropertyId, UIA_HeaderItemControlTypeId,
    UIA_HeadingLevelPropertyId, UIA_HelpTextPropertyId, UIA_HyperlinkControlTypeId,
    UIA_ImageControlTypeId, UIA_InvokePatternId, UIA_IsContentElementPropertyId,
    UIA_IsControlElementPropertyId, UIA_IsDataValidForFormPropertyId, UIA_IsDialogPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_IsRequiredForFormPropertyId, UIA_ItemStatusPropertyId,
    UIA_LevelPropertyId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_LiveSettingPropertyId, UIA_MenuBarControlTypeId, UIA_MenuControlTypeId,
    UIA_MenuItemControlTypeId, UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId,
    UIA_OrientationPropertyId, UIA_PaneControlTypeId, UIA_PositionInSetPropertyId,
    UIA_ProcessIdPropertyId, UIA_ProgressBarControlTypeId, UIA_ProviderDescriptionPropertyId,
    UIA_RadioButtonControlTypeId, UIA_RangeValueIsReadOnlyPropertyId,
    UIA_RangeValueLargeChangePropertyId, UIA_RangeValueMaximumPropertyId,
    UIA_RangeValueMinimumPropertyId, UIA_RangeValuePatternId, UIA_RangeValueSmallChangePropertyId,
    UIA_RangeValueValuePropertyId, UIA_ScrollItemPatternId, UIA_ScrollPatternId,
    UIA_SelectionCanSelectMultiplePropertyId, UIA_SelectionIsSelectionRequiredPropertyId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionItemPatternId, UIA_SelectionPatternId,
    UIA_SeparatorControlTypeId, UIA_SizeOfSetPropertyId, UIA_SliderControlTypeId,
    UIA_SpinnerControlTypeId, UIA_StatusBarControlTypeId, UIA_TabControlTypeId,
    UIA_TabItemControlTypeId, UIA_TableControlTypeId, UIA_TableItemPatternId, UIA_TablePatternId,
    UIA_TableRowOrColumnMajorPropertyId, UIA_TextControlTypeId, UIA_TextPatternId,
    UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId, UIA_ToolBarControlTypeId,
    UIA_ToolTipControlTypeId, UIA_TreeControlTypeId, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
    UIA_WindowControlTypeId, UIA_WindowIsModalPropertyId, UIA_WindowIsTopmostPropertyId,
    UIA_WindowPatternId, UiaAppendRuntimeId, UiaHostProviderFromHwnd, UiaRect,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{BOOL, BSTR, Error, HRESULT, PCWSTR, Result as WinResult, implement};
use zenui_presentation::{NodeId, SnapshotAction, SnapshotOrientation};
use zenui_render::Rect;
use zenui_style::vocabulary::Role;

use super::{
    AccessibilityTree, AccessibleNode, ControlType, LiveRegion, PhysicalRect, UiAction,
    WindowAccessibility, grid, overlays, patterns, scroll, text,
};

/// 构造某个窗口的 fragment root provider。
pub(crate) fn fragment_root(window: &Arc<WindowAccessibility>) -> IRawElementProviderSimple {
    ZenProvider {
        window: Arc::downgrade(window),
        key: ProviderKey::Window,
    }
    .into()
}

/// 在 provider 调用线程上解析当前发布中的节点；元素 provider 与模式 provider 共用。
pub(super) fn resolve_node(
    window: &Weak<WindowAccessibility>,
    node: NodeId,
) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>, usize)> {
    let window = window.upgrade().ok_or_else(element_not_available)?;
    let tree = window.tree().ok_or_else(element_not_available)?;
    let index = tree.index_of(node).ok_or_else(element_not_available)?;
    Ok((window, tree, index))
}

/// 发布时的启用状态与当前原生窗口启用状态都为真。
pub(super) fn node_enabled(window: &WindowAccessibility, node: &AccessibleNode) -> bool {
    node.enabled && window_enabled(window.hwnd())
}

/// 解析当前发布中仍启用的节点；写 pattern 共用的身份、发布与启用检查。
///
/// 禁用目标按 UIA 契约报告元素不可用；只读查询不要使用这个入口，它们仍需
/// 能读取禁用元素的名称、状态与边界。
pub(super) fn available_node(
    window: &Weak<WindowAccessibility>,
    node: NodeId,
) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>, usize)> {
    let (window, tree, index) = resolve_node(window, node)?;
    let published = tree.node_at(index).ok_or_else(element_not_available)?;
    if !node_enabled(&window, published) {
        return Err(element_not_available());
    }
    Ok((window, tree, index))
}

pub(super) fn window_enabled(hwnd: HWND) -> bool {
    // 安全：句柄只用于线程安全的启用状态查询；销毁后返回 false。
    unsafe { IsWindowEnabled(hwnd) }.as_bool()
}

/// Invoke 模式：只把动作入队，由 UI 线程重验后执行。
#[implement(IInvokeProvider)]
struct InvokePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IInvokeProvider_Impl for InvokePattern_Impl {
    fn Invoke(&self) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.has_action(SnapshotAction::Click) {
            return Err(not_supported());
        }
        if !window.enqueue_node(UiAction::Invoke { node: self.node }) {
            return Err(element_not_available());
        }
        Ok(())
    }
}

/// 三态开关状态：部分选中优先于勾选值。
pub(super) fn toggle_state_value(checked: bool, indeterminate: Option<bool>) -> ToggleState {
    if indeterminate == Some(true) {
        ToggleState_Indeterminate
    } else if checked {
        ToggleState_On
    } else {
        ToggleState_Off
    }
}

/// Toggle 模式：状态来自发布树，切换动作由 UI 线程读取最新状态后执行。
#[implement(IToggleProvider)]
struct TogglePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IToggleProvider_Impl for TogglePattern_Impl {
    fn Toggle(&self) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.has_action(SnapshotAction::Change) || node.toggle_state().is_none() {
            return Err(not_supported());
        }
        if node.is_read_only() {
            return Err(not_supported());
        }
        if !window.enqueue_node(UiAction::Toggle { node: self.node }) {
            return Err(element_not_available());
        }
        Ok(())
    }

    #[allow(non_snake_case)]
    fn ToggleState(&self) -> WinResult<ToggleState> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        node.uia_toggle_state().ok_or_else(not_supported)
    }
}

/// ScrollItem 模式：把元素滚进最近的可滚动祖先。
///
/// provider 线程只校验树身份并排队；UI 线程按最新场景计算每个祖先容器
/// 的目标偏移。没有可滚动祖先或元素已卸载时返回不可用，不静默成功。
#[implement(IScrollItemProvider)]
struct ScrollItemPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IScrollItemProvider_Impl for ScrollItemPattern_Impl {
    fn ScrollIntoView(&self) -> WinResult<()> {
        let (window, tree) = resolve_scroll_item(&self.window, self.node)?;
        if !window_enabled(window.hwnd()) || !tree.root().enabled() {
            return Err(element_not_available());
        }
        if !window.enqueue_scroll_item(self.node) {
            return Err(element_not_available());
        }
        Ok(())
    }
}

/// ScrollItem 的前置检查：节点仍可用、祖先链里有可滚动容器。
fn resolve_scroll_item(
    window: &Weak<WindowAccessibility>,
    node: NodeId,
) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>)> {
    let (window, tree, index) = available_node(window, node)?;
    let _ = tree.node_at(index).ok_or_else(element_not_available)?;
    if tree.scroll_ancestor(index).is_none() {
        return Err(not_supported());
    }
    Ok((window, tree))
}

/// Value 模式：返回值立即读取，写入排入队列。
#[implement(IValueProvider)]
struct ValuePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IValueProvider_Impl for ValuePattern_Impl {
    fn SetValue(&self, val: &PCWSTR) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        // 安全：val 由 UIA 传入，按契约是以 NUL 结尾的有效宽字符串。
        let value = unsafe { val.to_string() }.map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        if node.has_action(SnapshotAction::Input)
            && !node.composing
            && !node.is_read_only()
            && window.enqueue_node(UiAction::ReplaceValue {
                node: self.node,
                text: value,
            })
        {
            return Ok(());
        }
        Err(element_not_available())
    }

    fn Value(&self) -> WinResult<BSTR> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let value = node.value().ok_or_else(not_supported)?;
        Ok(BSTR::from(value))
    }

    #[allow(non_snake_case)]
    fn IsReadOnly(&self) -> WinResult<BOOL> {
        let (window, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let writable = node_enabled(&window, node)
            && node.has_action(SnapshotAction::Input)
            && !node.composing
            && !node.is_read_only();
        Ok(BOOL::from(!writable))
    }
}

#[derive(Clone, Copy)]
pub(super) enum ProviderKey {
    Window,
    Node(NodeId),
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
pub(super) struct ZenProvider {
    pub(super) window: Weak<WindowAccessibility>,
    pub(super) key: ProviderKey,
}

impl ZenProvider {
    fn resolve(&self) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>, usize)> {
        match self.key {
            ProviderKey::Window => {
                let window = self.window.upgrade().ok_or_else(element_not_available)?;
                let tree = window.tree().ok_or_else(element_not_available)?;
                Ok((window, tree, 0))
            }
            ProviderKey::Node(node) => resolve_node(&self.window, node),
        }
    }

    fn provider_for(
        &self,
        tree: &AccessibilityTree,
        index: usize,
    ) -> WinResult<IRawElementProviderFragment> {
        let key = if index == 0 {
            ProviderKey::Window
        } else {
            let node = tree
                .node_at(index)
                .and_then(AccessibleNode::node_id)
                .ok_or_else(element_not_available)?;
            ProviderKey::Node(node)
        };
        Ok(ZenProvider {
            window: self.window.clone(),
            key,
        }
        .into())
    }

    fn root_provider(&self) -> WinResult<IRawElementProviderFragmentRoot> {
        Ok(ZenProvider {
            window: self.window.clone(),
            key: ProviderKey::Window,
        }
        .into())
    }

    fn live_enabled(&self, window: &WindowAccessibility) -> bool {
        window_enabled(window.hwnd())
    }

    fn window_bounds(
        &self,
        window: &WindowAccessibility,
        tree: &AccessibilityTree,
        node: &AccessibleNode,
    ) -> PhysicalRect {
        tree.bounds(node, client_origin(window.hwnd()))
    }
}

impl IRawElementProviderSimple_Impl for ZenProvider_Impl {
    #[allow(non_snake_case)]
    fn ProviderOptions(&self) -> WinResult<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    #[allow(non_snake_case)]
    fn GetPatternProvider(
        &self,
        patternid: windows::Win32::UI::Accessibility::UIA_PATTERN_ID,
    ) -> WinResult<windows::core::IUnknown> {
        let (_, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if patternid == UIA_ScrollPatternId {
            // 只有内容真的溢出的容器才暴露 ScrollPattern；窗口根与任意滚动
            // 容器共用同一个 provider，目标身份来自 provider 创建时的键。
            if !node.is_scroll_container() {
                return Err(Error::empty());
            }
            let target = node.node_id();
            return Ok(scroll::provider(self.window.clone(), target).into());
        }
        if patternid == UIA_ScrollItemPatternId {
            // ScrollItem 让容器内元素把自己滚进最近的可滚动祖先；窗口根与
            // 没有可滚动祖先的节点不暴露。写动作由 UI 线程按最新场景重验。
            let id = node.node_id().ok_or_else(element_not_available)?;
            if tree.scroll_ancestor(index).is_none() {
                return Err(Error::empty());
            }
            return Ok(ScrollItemPattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_WindowPatternId && node.is_dialog() {
            // 窗口内对话框没有独立 HWND，控制类型保持 Pane；WindowPattern
            // 只报告已提交的模态/置顶状态，Close 与视觉状态没有契约。
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(overlays::window_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_InvokePatternId && node.has_action(SnapshotAction::Click) {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(InvokePattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_TogglePatternId
            && node.has_action(SnapshotAction::Change)
            && node.toggle_state().is_some()
        {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(TogglePattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_ValuePatternId && node.value().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(ValuePattern {
                window: self.window.clone(),
                node: id,
            }
            .into());
        }
        if patternid == UIA_SelectionItemPatternId && node.is_selection_item() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::selection_item_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_SelectionPatternId && node.is_selection_container() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::selection_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_ExpandCollapsePatternId && node.is_expandable() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::expand_collapse_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_RangeValuePatternId && node.is_range_value() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(patterns::range_value_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_GridPatternId && node.grid().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::grid_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_GridItemPatternId && node.grid_item().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::grid_item_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_TablePatternId && node.table().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::table_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_TableItemPatternId && node.table_item().is_some() {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(grid::table_item_provider(self.window.clone(), id).into());
        }
        if patternid == UIA_TextPatternId
            && node.control_type() == ControlType::Edit
            && node.value().is_some()
        {
            let id = node.node_id().ok_or_else(element_not_available)?;
            return Ok(text::provider(self.window.clone(), id).into());
        }
        Err(Error::empty())
    }

    #[allow(non_snake_case)]
    fn GetPropertyValue(
        &self,
        propertyid: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
    ) -> WinResult<VARIANT> {
        let (window, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let enabled = node.enabled && self.live_enabled(&window);
        if propertyid == UIA_NamePropertyId {
            return Ok(bstr_variant(&node.name));
        }
        // 描述来自 `described-by` 目标的已提交文本；没有描述关系时属性为空。
        if propertyid == UIA_HelpTextPropertyId {
            return Ok(bstr_variant(node.help_text().unwrap_or_default()));
        }
        // UIA 没有独立的 SortDirection 属性；排序列头按平台惯例把方向写进
        // ItemStatus，读屏与 Inspect 读取同一份已提交语义。
        if propertyid == UIA_ItemStatusPropertyId {
            return Ok(bstr_variant(node.sort_direction().map_or(
                "",
                |direction| match direction {
                    zenui_presentation::SnapshotSortDirection::Ascending => "Ascending",
                    zenui_presentation::SnapshotSortDirection::Descending => "Descending",
                },
            )));
        }
        // 助记符是静态元数据：禁用节点仍报告声明的键，只是不会被激活；
        // 隐藏窗口没有发布树，关闭的 overlay 子树不在树里。
        if propertyid == UIA_AccessKeyPropertyId || propertyid == UIA_AcceleratorKeyPropertyId {
            return Ok(bstr_variant(
                node.access_key
                    .map_or_else(String::new, access_key_text)
                    .as_str(),
            ));
        }
        if propertyid == UIA_AutomationIdPropertyId {
            return Ok(bstr_variant(&node.automation_id));
        }
        if propertyid == UIA_ControlTypePropertyId {
            return Ok(i32_variant(uia_id(node.control_type)));
        }
        if propertyid == UIA_ClassNamePropertyId {
            return Ok(bstr_variant(node.tag));
        }
        if propertyid == UIA_FrameworkIdPropertyId {
            return Ok(bstr_variant("ZenUI"));
        }
        if propertyid == UIA_ProviderDescriptionPropertyId {
            return Ok(bstr_variant("ZenUI accessibility provider"));
        }
        if propertyid == UIA_ProcessIdPropertyId {
            return Ok(i32_variant(std::process::id() as i32));
        }
        if propertyid == UIA_IsEnabledPropertyId {
            return Ok(bool_variant(enabled));
        }
        if propertyid == UIA_IsKeyboardFocusablePropertyId {
            return Ok(bool_variant(
                node.focusable && (enabled || (self.live_enabled(&window) && node.aria_disabled)),
            ));
        }
        if propertyid == UIA_HasKeyboardFocusPropertyId {
            let effective_focus = tree.effective_focused_index() == Some(index);
            return Ok(bool_variant(
                effective_focus
                    && (enabled || (self.live_enabled(&window) && node.aria_disabled))
                    && window_is_foreground(window.hwnd()),
            ));
        }
        if propertyid == UIA_IsOffscreenPropertyId {
            return Ok(bool_variant(node.offscreen));
        }
        if propertyid == UIA_IsPasswordPropertyId {
            return Ok(bool_variant(node.is_password()));
        }
        if propertyid == UIA_IsControlElementPropertyId
            || propertyid == UIA_IsContentElementPropertyId
        {
            return Ok(bool_variant(true));
        }
        if propertyid == UIA_IsDialogPropertyId {
            return Ok(bool_variant(node.is_dialog()));
        }
        // WindowPattern 的读取属性同时按元素属性发布：客户端无需取回 pattern
        // 就能读取这两个已提交语义；写方法仍只由 WindowPattern 提供。
        if propertyid == UIA_WindowIsModalPropertyId {
            return Ok(bool_variant(node.is_dialog() && node.modal() == Some(true)));
        }
        if propertyid == UIA_WindowIsTopmostPropertyId {
            return Ok(bool_variant(
                node.is_dialog() && tree.topmost_modal_root() == Some(index),
            ));
        }
        if propertyid == UIA_LiveSettingPropertyId
            && let Some(region) = node.live_region()
        {
            return Ok(i32_variant(live_setting_value(region)));
        }
        if propertyid == UIA_ToggleToggleStatePropertyId
            && let Some(state) = node.uia_toggle_state()
        {
            return Ok(i32_variant(state.0));
        }
        if propertyid == UIA_SelectionItemIsSelectedPropertyId
            && let Some(selected) = node.selected
        {
            return Ok(bool_variant(selected));
        }
        if node.is_selection_container() {
            if propertyid == UIA_SelectionCanSelectMultiplePropertyId {
                return Ok(bool_variant(node.multi_selectable == Some(true)));
            }
            if propertyid == UIA_SelectionIsSelectionRequiredPropertyId {
                return Ok(bool_variant(node.required));
            }
        }
        if propertyid == UIA_ExpandCollapseExpandCollapseStatePropertyId
            && let Some(expanded) = node.expanded
        {
            return Ok(i32_variant(expand_collapse_state(expanded).0));
        }
        if let Some(range) = node.range {
            if propertyid == UIA_RangeValueValuePropertyId {
                return Ok(f64_variant(range.value()));
            }
            if propertyid == UIA_RangeValueMinimumPropertyId {
                return Ok(f64_variant(range.min()));
            }
            if propertyid == UIA_RangeValueMaximumPropertyId {
                return Ok(f64_variant(range.max()));
            }
            if propertyid == UIA_RangeValueSmallChangePropertyId {
                return Ok(f64_variant(range.small_change()));
            }
            if propertyid == UIA_RangeValueLargeChangePropertyId {
                return Ok(f64_variant(range.large_change()));
            }
            if propertyid == UIA_RangeValueIsReadOnlyPropertyId {
                return Ok(bool_variant(range.read_only()));
            }
        }
        // Grid/Table 的分量与行列位置同时按元素属性发布：客户端无需取回
        // pattern 就能读取这些已提交结构；表头集合只在 pattern 方法里发布。
        if let Some(grid) = node.grid {
            if propertyid == UIA_GridRowCountPropertyId {
                return Ok(i32_variant(grid.row_count()));
            }
            if propertyid == UIA_GridColumnCountPropertyId {
                return Ok(i32_variant(grid.column_count()));
            }
        }
        if let Some(item) = node.grid_item {
            if propertyid == UIA_GridItemRowPropertyId {
                return Ok(i32_variant(item.row()));
            }
            if propertyid == UIA_GridItemColumnPropertyId {
                return Ok(i32_variant(item.column()));
            }
            if propertyid == UIA_GridItemRowSpanPropertyId {
                return Ok(i32_variant(item.row_span()));
            }
            if propertyid == UIA_GridItemColumnSpanPropertyId {
                return Ok(i32_variant(item.column_span()));
            }
        }
        if propertyid == UIA_TableRowOrColumnMajorPropertyId && node.table().is_some() {
            return Ok(i32_variant(RowOrColumnMajor_RowMajor.0));
        }
        if propertyid == UIA_LevelPropertyId
            && let Some(level) = node.level
        {
            return Ok(i32_variant(i32::from(level)));
        }
        // UIA 的 Level 是树项层级；标题层级是另一个属性，只发布在 heading 上。
        if propertyid == UIA_HeadingLevelPropertyId
            && node.role() == Some(Role::Heading)
            && let Some(level) = node.level
        {
            return Ok(i32_variant(i32::from(level)));
        }
        if propertyid == UIA_PositionInSetPropertyId
            && let Some(position) = node.position_in_set
        {
            return Ok(i32_variant(position));
        }
        if propertyid == UIA_SizeOfSetPropertyId
            && let Some(size) = node.size_of_set
        {
            return Ok(i32_variant(size));
        }
        if propertyid == UIA_OrientationPropertyId {
            return Ok(node
                .orientation
                .map_or_else(VARIANT::default, |orientation| {
                    let orientation = match orientation {
                        SnapshotOrientation::Horizontal => OrientationType_Horizontal,
                        SnapshotOrientation::Vertical => OrientationType_Vertical,
                    };
                    i32_variant(orientation.0)
                }));
        }
        if propertyid == UIA_IsRequiredForFormPropertyId {
            return Ok(bool_variant(node.required));
        }
        // UIA 的 IsDataValidForForm 是“有效”的正向属性；未声明 invalid 状态的
        // 节点保持有效默认值。
        if propertyid == UIA_IsDataValidForFormPropertyId {
            return Ok(bool_variant(node.invalid() != Some(true)));
        }
        if propertyid == UIA_BoundingRectanglePropertyId {
            let bounds = self.window_bounds(&window, &tree, node);
            // 安全：四个 f64 复制进 VARIANT 持有的 SAFEARRAY。
            return unsafe {
                InitVariantFromDoubleArray(&[bounds.left, bounds.top, bounds.width, bounds.height])
            };
        }
        if propertyid == UIA_NativeWindowHandlePropertyId && index == 0 {
            return Ok(i32_variant(window.hwnd().0 as isize as i32));
        }
        Ok(VARIANT::default())
    }

    #[allow(non_snake_case)]
    fn HostRawElementProvider(&self) -> WinResult<IRawElementProviderSimple> {
        let (window, _, index) = self.resolve()?;
        if index != 0 {
            return Err(Error::empty());
        }
        // 安全：句柄只用于查询宿主 provider；窗口销毁时返回错误。
        unsafe { UiaHostProviderFromHwnd(window.hwnd()) }
    }
}

impl IRawElementProviderFragment_Impl for ZenProvider_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> WinResult<IRawElementProviderFragment> {
        let (_, tree, index) = self.resolve()?;
        let target = if direction == NavigateDirection_Parent {
            tree.parent_index(index)
        } else if direction == NavigateDirection_FirstChild {
            tree.child_indices(index)
                .and_then(|children| children.first().copied())
        } else if direction == NavigateDirection_LastChild {
            tree.child_indices(index)
                .and_then(|children| children.last().copied())
        } else if direction == NavigateDirection_NextSibling
            || direction == NavigateDirection_PreviousSibling
        {
            let parent = tree.parent_index(index).ok_or_else(Error::empty)?;
            let siblings = tree.child_indices(parent).ok_or_else(Error::empty)?;
            let position = siblings
                .iter()
                .position(|sibling| *sibling == index)
                .ok_or_else(Error::empty)?;
            if direction == NavigateDirection_NextSibling {
                siblings.get(position + 1).copied()
            } else {
                position
                    .checked_sub(1)
                    .and_then(|position| siblings.get(position).copied())
            }
        } else {
            None
        };
        match target {
            Some(target) => self.provider_for(&tree, target),
            None => Err(Error::empty()),
        }
    }

    fn GetRuntimeId(&self) -> WinResult<*mut SAFEARRAY> {
        let (_, tree, index) = self.resolve()?;
        if index == 0 {
            return Ok(std::ptr::null_mut());
        }
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let runtime_id = node.runtime_id.ok_or_else(element_not_available)?;
        safe_array_i32(&[UiaAppendRuntimeId as i32, runtime_id])
    }

    fn BoundingRectangle(&self) -> WinResult<UiaRect> {
        let (window, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let bounds = self.window_bounds(&window, &tree, node);
        Ok(UiaRect {
            left: bounds.left,
            top: bounds.top,
            width: bounds.width,
            height: bounds.height,
        })
    }

    fn GetEmbeddedFragmentRoots(&self) -> WinResult<*mut SAFEARRAY> {
        let _ = self.resolve()?;
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> WinResult<()> {
        let (window, tree, index) = self.resolve()?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if index == 0 {
            return Err(not_supported());
        }
        if !node_enabled(&window, node) && !(self.live_enabled(&window) && node.aria_disabled) {
            return Err(element_not_available());
        }
        if !node.focusable {
            return Err(not_supported());
        }
        let id = node.node_id().ok_or_else(element_not_available)?;
        // 前台检查留给 UI 线程：从 provider 调用到执行之间窗口可能已经切到前台。
        if !window.enqueue_node(UiAction::SetFocus { node: id }) {
            return Err(element_not_available());
        }
        Ok(())
    }

    fn FragmentRoot(&self) -> WinResult<IRawElementProviderFragmentRoot> {
        let _ = self.resolve()?;
        self.root_provider()
    }
}

impl IRawElementProviderFragmentRoot_Impl for ZenProvider_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> WinResult<IRawElementProviderFragment> {
        let (window, tree, _) = self.resolve()?;
        let scale = f64::from(tree.scale());
        if scale <= 0.0 {
            return Err(Error::empty());
        }
        let origin = client_origin(window.hwnd());
        let local_x = (x - f64::from(origin.0)) / scale;
        let local_y = (y - f64::from(origin.1)) / scale;
        let viewport = tree.root().rect;
        if local_x < 0.0
            || local_y < 0.0
            || local_x >= f64::from(viewport.width)
            || local_y >= f64::from(viewport.height)
        {
            return Err(Error::empty());
        }
        for index in (1..tree.nodes.len()).rev() {
            let node = &tree.nodes[index];
            if node.offscreen {
                continue;
            }
            let rect = node.rect;
            if local_x >= f64::from(rect.x)
                && local_x < f64::from(rect.x + rect.width)
                && local_y >= f64::from(rect.y)
                && local_y < f64::from(rect.y + rect.height)
            {
                return self.provider_for(&tree, index);
            }
        }
        // 视口内没有子节点命中时，窗口根就是该点上的元素。
        self.provider_for(&tree, 0)
    }

    fn GetFocus(&self) -> WinResult<IRawElementProviderFragment> {
        let (window, tree, _) = self.resolve()?;
        if !self.live_enabled(&window) || !window_is_foreground(window.hwnd()) {
            return Err(Error::empty());
        }
        match tree.effective_focused_index() {
            Some(index) => self.provider_for(&tree, index),
            None => Err(Error::empty()),
        }
    }
}

fn uia_id(control: ControlType) -> i32 {
    let id = match control {
        ControlType::Window => UIA_WindowControlTypeId,
        ControlType::Group => UIA_GroupControlTypeId,
        ControlType::ToolBar => UIA_ToolBarControlTypeId,
        ControlType::List => UIA_ListControlTypeId,
        ControlType::ListItem => UIA_ListItemControlTypeId,
        ControlType::Text => UIA_TextControlTypeId,
        ControlType::Button => UIA_ButtonControlTypeId,
        ControlType::CheckBox => UIA_CheckBoxControlTypeId,
        ControlType::Edit => UIA_EditControlTypeId,
        ControlType::Custom => UIA_CustomControlTypeId,
        ControlType::RadioButton => UIA_RadioButtonControlTypeId,
        ControlType::ComboBox => UIA_ComboBoxControlTypeId,
        ControlType::Tab => UIA_TabControlTypeId,
        ControlType::TabItem => UIA_TabItemControlTypeId,
        ControlType::Pane => UIA_PaneControlTypeId,
        ControlType::ToolTip => UIA_ToolTipControlTypeId,
        ControlType::ProgressBar => UIA_ProgressBarControlTypeId,
        ControlType::Slider => UIA_SliderControlTypeId,
        ControlType::Tree => UIA_TreeControlTypeId,
        ControlType::TreeItem => UIA_TreeItemControlTypeId,
        ControlType::Table => UIA_TableControlTypeId,
        ControlType::DataItem => UIA_DataItemControlTypeId,
        ControlType::HeaderItem => UIA_HeaderItemControlTypeId,
        ControlType::Hyperlink => UIA_HyperlinkControlTypeId,
        ControlType::MenuBar => UIA_MenuBarControlTypeId,
        ControlType::Menu => UIA_MenuControlTypeId,
        ControlType::MenuItem => UIA_MenuItemControlTypeId,
        ControlType::DataGrid => UIA_DataGridControlTypeId,
        ControlType::Spinner => UIA_SpinnerControlTypeId,
        ControlType::Document => UIA_DocumentControlTypeId,
        ControlType::Separator => UIA_SeparatorControlTypeId,
        ControlType::StatusBar => UIA_StatusBarControlTypeId,
        ControlType::Image => UIA_ImageControlTypeId,
    };
    id.0
}

/// 已提交布尔展开状态到 UIA ExpandCollapseState 的映射。
///
/// 类型化语义只有展开/折叠两态；没有部分展开或叶子节点的独立声明。
pub(crate) fn expand_collapse_state(
    expanded: bool,
) -> windows::Win32::UI::Accessibility::ExpandCollapseState {
    if expanded {
        ExpandCollapseState_Expanded
    } else {
        ExpandCollapseState_Collapsed
    }
}

/// 实时区域优先级到 UIA LiveSetting 数值的映射。
///
/// UIA 的 LiveSetting 是 `Off = 0`、`Polite = 1`、`Assertive = 2`；本框架
/// 只为实际会播报的区域暴露该属性，因此 `Off` 不出现。
pub(crate) const fn live_setting_value(region: LiveRegion) -> i32 {
    match region {
        LiveRegion::Polite => 1,
        LiveRegion::Assertive => 2,
    }
}

pub(super) fn element_not_available() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

pub(super) fn not_supported() -> Error {
    Error::from_hresult(HRESULT(UIA_E_NOTSUPPORTED as i32))
}

pub(super) fn invalid_operation() -> Error {
    Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32))
}

pub(crate) fn window_is_foreground(hwnd: HWND) -> bool {
    // 安全：只比较前台窗口句柄。
    unsafe { GetForegroundWindow() == hwnd }
}

pub(super) fn client_origin(hwnd: HWND) -> (i32, i32) {
    let mut point = POINT { x: 0, y: 0 };
    // 安全：point 是本地输出缓冲；句柄只用于线程安全的坐标查询。
    if unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
        (point.x, point.y)
    } else {
        (0, 0)
    }
}

pub(super) fn physical_rect(rect: Rect, origin: (i32, i32), scale: f32) -> PhysicalRect {
    let scale = f64::from(scale);
    PhysicalRect {
        left: f64::from(origin.0) + f64::from(rect.x) * scale,
        top: f64::from(origin.1) + f64::from(rect.y) * scale,
        width: f64::from(rect.width) * scale,
        height: f64::from(rect.height) * scale,
    }
}

/// UIA 助记符文本：`Alt+` 加字符大写。
///
/// ZenUI 的 access key 没有独立于 Alt 的快捷键概念，AccessKey 与
/// AcceleratorKey 因此报告同一个组合。
fn access_key_text(character: char) -> String {
    let mut text = String::from("Alt+");
    text.extend(character.to_uppercase());
    text
}

pub(super) fn bstr_variant(value: &str) -> VARIANT {
    scalar_variant(
        VT_BSTR,
        VARIANT_0_0_0 {
            bstrVal: ManuallyDrop::new(BSTR::from(value)),
        },
    )
}

pub(super) fn bool_variant(value: bool) -> VARIANT {
    scalar_variant(
        VT_BOOL,
        VARIANT_0_0_0 {
            boolVal: VARIANT_BOOL(if value {
                VARIANT_TRUE.0
            } else {
                VARIANT_FALSE.0
            }),
        },
    )
}

pub(super) fn i32_variant(value: i32) -> VARIANT {
    scalar_variant(VT_I4, VARIANT_0_0_0 { lVal: value })
}

pub(super) fn f64_variant(value: f64) -> VARIANT {
    scalar_variant(VT_R8, VARIANT_0_0_0 { dblVal: value })
}

fn scalar_variant(vt: VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: value,
            }),
        },
    }
}

fn safe_array_i32(values: &[i32]) -> WinResult<*mut SAFEARRAY> {
    // 安全：数组与索引都是本地值；创建的 SAFEARRAY 交给 UIA 持有。
    unsafe {
        let array = SafeArrayCreateVector(VT_I4, 0, values.len() as u32);
        if array.is_null() {
            return Err(Error::from_hresult(E_OUTOFMEMORY));
        }
        for (position, value) in values.iter().enumerate() {
            let index = position as i32;
            if let Err(error) = SafeArrayPutElement(array, &index, (value as *const i32).cast()) {
                let _ = SafeArrayDestroy(array);
                return Err(error);
            }
        }
        Ok(array)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_type_maps_to_its_uia_control_type_id() {
        let mappings = [
            (ControlType::Window, UIA_WindowControlTypeId),
            (ControlType::Group, UIA_GroupControlTypeId),
            (ControlType::ToolBar, UIA_ToolBarControlTypeId),
            (ControlType::List, UIA_ListControlTypeId),
            (ControlType::ListItem, UIA_ListItemControlTypeId),
            (ControlType::Text, UIA_TextControlTypeId),
            (ControlType::Button, UIA_ButtonControlTypeId),
            (ControlType::CheckBox, UIA_CheckBoxControlTypeId),
            (ControlType::Edit, UIA_EditControlTypeId),
            (ControlType::Custom, UIA_CustomControlTypeId),
            (ControlType::RadioButton, UIA_RadioButtonControlTypeId),
            (ControlType::ComboBox, UIA_ComboBoxControlTypeId),
            (ControlType::Tab, UIA_TabControlTypeId),
            (ControlType::TabItem, UIA_TabItemControlTypeId),
            (ControlType::Pane, UIA_PaneControlTypeId),
            (ControlType::ToolTip, UIA_ToolTipControlTypeId),
            (ControlType::ProgressBar, UIA_ProgressBarControlTypeId),
            (ControlType::Slider, UIA_SliderControlTypeId),
            (ControlType::Tree, UIA_TreeControlTypeId),
            (ControlType::TreeItem, UIA_TreeItemControlTypeId),
            (ControlType::Table, UIA_TableControlTypeId),
            (ControlType::DataItem, UIA_DataItemControlTypeId),
            (ControlType::HeaderItem, UIA_HeaderItemControlTypeId),
            (ControlType::Hyperlink, UIA_HyperlinkControlTypeId),
            (ControlType::MenuBar, UIA_MenuBarControlTypeId),
            (ControlType::Menu, UIA_MenuControlTypeId),
            (ControlType::MenuItem, UIA_MenuItemControlTypeId),
            (ControlType::DataGrid, UIA_DataGridControlTypeId),
            (ControlType::Spinner, UIA_SpinnerControlTypeId),
            (ControlType::Document, UIA_DocumentControlTypeId),
            (ControlType::Separator, UIA_SeparatorControlTypeId),
            (ControlType::StatusBar, UIA_StatusBarControlTypeId),
            (ControlType::Image, UIA_ImageControlTypeId),
        ];
        assert_eq!(
            mappings.len(),
            33,
            "each ControlType has exactly one UIA id"
        );
        for (control, expected) in mappings {
            assert_eq!(uia_id(control), expected.0, "control {control:?}");
        }
    }
}
