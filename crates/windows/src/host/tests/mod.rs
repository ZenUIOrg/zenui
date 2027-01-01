//! 宿主的单元与行为测试；生产实现位于父模块 `host`。
//!
//! 测试仍是 `host` 的后代模块，因此可以访问宿主的私有项；共享 helper 在
//! `support`，用例按 lifecycle/window、input、IME、GPU、菜单/托盘/对话框、
//! accessibility、preferences 与 soak 组织。
//!
//! GPU 与 UIA 用例共享显示和合成资源：用 `--test-threads=1` 串行运行；先清理
//! 残留的 `zenui-windows` 测试进程；每个 worktree 使用独立的 `CARGO_TARGET_DIR`，
//! 避免跨 ref 复用陈旧二进制。

#![allow(unused_braces)]

use super::*;
use crate::host::accessibility::{
    ControlType, ProviderAction, ScrollCommand, ScrollRequest, UiAction, UiActionRequest,
};
use crate::host::clipboard::ClipboardError;
use crate::host::menu_tray::menus::{NativeAccelerator, NativeMenu};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IInvokeProvider, IRawElementProviderFragment, IRawElementProviderSimple, IScrollItemProvider,
    IScrollProvider, ITextProvider, ITextRangeProvider, IToggleProvider, IValueProvider,
    NavigateDirection_FirstChild, NavigateDirection_NextSibling,
    ProviderOptions_ServerSideProvider, ScrollAmount, ScrollAmount_LargeDecrement,
    ScrollAmount_LargeIncrement, ScrollAmount_NoAmount, ScrollAmount_SmallDecrement,
    ScrollAmount_SmallIncrement, SupportedTextSelection_Single, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit_Character, ToggleState_Indeterminate, ToggleState_Off,
    ToggleState_On, UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION, UIA_E_NOTSUPPORTED,
    UIA_FontNameAttributeId, UIA_InvokePatternId, UIA_NamePropertyId, UIA_ScrollItemPatternId,
    UIA_ScrollPatternId, UIA_ScrollPatternNoScroll, UIA_TextPatternId, UIA_TogglePatternId,
    UIA_ToggleToggleStatePropertyId, UIA_ValuePatternId, UiaAppendRuntimeId, UiaPoint,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardState, IsWindowEnabled, SetKeyboardState, VK_A, VK_C, VK_MENU, VK_NEXT, VK_S, VK_V,
    VK_X, VK_Y, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CopyAcceleratorTableW, FindWindowW, GCL_STYLE, GetClassLongPtrW, GetMenuItemCount,
    GetMenuItemID, GetMenuState, GetMenuStringW, GetSubMenu, HMENU, IsMenu, MENU_ITEM_FLAGS,
    MF_BYCOMMAND, MF_BYPOSITION, MF_CHECKED, MF_GRAYED, SendMessageW,
};
use windows::core::{BSTR, HRESULT, Interface, w};
use zenui_demo::{TodoFilter, TodoId, TodoRow, TodoStore};
use zenui_macro::{component, view};
use zenui_render::{DecorationKind, FontAsset};
use zenui_runtime::model::RowId;

use crate::host_id::to_hwnd;

mod accessibility;
mod cursor;
mod foundation_events;
mod gesture;
mod gpu;
mod ime;
mod input;
mod lifecycle_window;
mod menu_tray_dialog;
mod motion;
mod nested_scroll;
mod node_context_menu;
mod pointer;
mod preferences;
mod scroll_extensions;
mod scrollbar_drag;
mod soak;
mod support;
