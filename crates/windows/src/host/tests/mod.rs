//! 宿主的单元与行为测试；生产实现位于父模块 `host`。
//!
//! 测试仍是 `host` 的后代模块，因此可以访问宿主的私有项；共享 helper 在
//! `support`，其余用例按 lifecycle/window、input、IME 与待拆分集合组织。

#![allow(unused_braces)]

use super::*;
use crate::accessibility::ControlType;
use crate::accessibility::ScrollRequest;
use crate::clipboard::ClipboardError;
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
    IInvokeProvider, IRawElementProviderFragment, IScrollProvider, ITextProvider,
    ITextRangeProvider, IToggleProvider, IValueProvider, NavigateDirection_FirstChild,
    NavigateDirection_NextSibling, ProviderOptions_ServerSideProvider, ScrollAmount,
    ScrollAmount_LargeDecrement, ScrollAmount_LargeIncrement, ScrollAmount_NoAmount,
    ScrollAmount_SmallDecrement, ScrollAmount_SmallIncrement, SupportedTextSelection_Single,
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character,
    ToggleState_Off, ToggleState_On, UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION,
    UIA_E_NOTSUPPORTED, UIA_FontNameAttributeId, UIA_InvokePatternId, UIA_NamePropertyId,
    UIA_ScrollItemPatternId, UIA_ScrollPatternId, UIA_ScrollPatternNoScroll, UIA_TextPatternId,
    UIA_TogglePatternId, UIA_ValuePatternId, UiaAppendRuntimeId, UiaPoint,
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
use zenui_render::{DecorationKind, FontAsset};

mod ime;
mod input;
mod lifecycle_window;
mod rest;
mod support;
