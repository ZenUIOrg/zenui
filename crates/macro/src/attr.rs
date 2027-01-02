//! intrinsic 元素的属性、语义、角色与事件槽降级。

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use rstml::node::NodeAttribute;
use syn::{Expr, spanned::Spanned};
use zenui_style::vocabulary::{AttrKey, EventKey, Role};

use super::{
    bool_literal, closure_literal, data_position, expression, inline_style, literal_kind,
    literal_string, unbraced,
};

pub(crate) fn lower_attribute(
    attribute: &NodeAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let NodeAttribute::Attribute(attribute) = attribute else {
        return Err(syn::Error::new_spanned(
            attribute,
            "view! does not implement spread attributes",
        ));
    };
    let key = attribute.key.to_string();
    if let Some(event) = key.strip_prefix("on:") {
        // `on:` 属于属性语法，不进事件键；登记校验只接受名字，事件名到
        // 构造器与参数形状的分派仍在下面按既有规则进行。
        EventKey::from_name(event)
            .map_err(|error| syn::Error::new_spanned(&attribute.key, error.to_string()))?;
        let expression = expression(attribute)?;
        let param = closure_param(expression);
        let constructor = match event {
            "click" if closure_arity(expression) == Some(0) => quote! { on_click0 },
            "click" => quote! { on_click },
            "click_capture" => quote! { on_click_capture },
            "click_bubble" => quote! { on_click_bubble },
            "dblclick" => quote! { on_dblclick },
            "contextmenu" => quote! { on_contextmenu },
            "contextmenu_capture" => quote! { on_contextmenu_capture },
            "contextmenu_bubble" => quote! { on_contextmenu_bubble },
            "input" if matches!(&param, Some(Param::Value(name)) if name == "String") => {
                quote! { on_input_string }
            }
            "input" => quote! { on_input },
            "change" if matches!(&param, Some(Param::Value(name)) if name == "bool") => {
                quote! { on_change_bool }
            }
            "change" => quote! { on_change },
            "submit" => quote! { on_submit },
            "reset" => quote! { on_reset },
            "keydown" => quote! { on_keydown },
            "keydown_capture" => quote! { on_keydown_capture },
            "keydown_bubble" => quote! { on_keydown_bubble },
            "keyup" => quote! { on_keyup },
            "keyup_capture" => quote! { on_keyup_capture },
            "keyup_bubble" => quote! { on_keyup_bubble },
            "focus" if matches!(&param, Some(Param::Value(name)) if name == "FocusEvent") => {
                quote! { on_focus_value }
            }
            "focus" => quote! { on_focus },
            "blur" if matches!(&param, Some(Param::Value(name)) if name == "BlurEvent") => {
                quote! { on_blur_value }
            }
            "blur" => quote! { on_blur },
            "focusin" => quote! { on_focusin },
            "focusout" => quote! { on_focusout },
            "compositionstart" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_start_value }
            }
            "compositionstart" => quote! { on_composition_start },
            "compositionupdate" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_update_value }
            }
            "compositionupdate" => quote! { on_composition_update },
            "compositionend" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_end_value }
            }
            "compositionend" => quote! { on_composition_end },
            "compositioncancel" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_cancel_value }
            }
            "compositioncancel" => quote! { on_composition_cancel },
            "beforeinput" => quote! { on_beforeinput },
            "copy" => quote! { on_copy },
            "paste" => quote! { on_paste },
            "cut" => quote! { on_cut },
            "selectionchange" => quote! { on_selectionchange },
            "scroll" => quote! { on_scroll },
            "scrollend" => quote! { on_scrollend },
            "resize" => quote! { on_resize },
            "lostpointercapture" => quote! { on_lost_pointer_capture },
            "tap" => quote! { on_tap },
            "longpress" => quote! { on_long_press },
            "panstart" => quote! { on_pan_start },
            "panmove" => quote! { on_pan_move },
            "panend" => quote! { on_pan_end },
            "pancancel" => quote! { on_pan_cancel },
            "pinchstart" => quote! { on_pinch_start },
            "pinchmove" => quote! { on_pinch_move },
            "pinchend" => quote! { on_pinch_end },
            "pinchcancel" => quote! { on_pinch_cancel },
            "anchorvisibility" => quote! { on_anchor_visibility },
            "anchorlost" => quote! { on_anchor_lost },
            "enterfinished" => quote! { on_enter_finished },
            "exitfinished" => quote! { on_exit_finished },
            "windowhidden" => quote! { on_window_hidden },
            "windowclosed" => quote! { on_window_closed },
            // 指针与滚轮构造器名由事件名机械派生：`pointerdown` →
            // `on_pointer_down`，`wheel_capture` → `on_wheel_capture`。
            other if other.starts_with("pointer") => {
                let constructor = format_ident!("on_{}", other.replacen("pointer", "pointer_", 1));
                quote! { #constructor }
            }
            other if other.starts_with("wheel") => {
                let constructor = format_ident!("on_{other}");
                quote! { #constructor }
            }
            other => {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    format!("unsupported event `{other}`"),
                ));
            }
        };
        // 零参数处理器按实际事件类型包装；包装后的闭包仍只在事件派发时调用
        // 用户闭包，且不能 consume/prevent_default。`on:click` 使用专门的
        // `on_click0`，其余事件槽在这里包一层 `&mut Payload`。
        let zero_argument = closure_arity(expression) == Some(0) && event != "click";
        // 按值 payload 的兼容适配器已废弃（按值副本无法传播 flow）；
        // `view!` 的兼容写法继续可用，因此只在它们上面局部压制废弃警告。
        let value_adapter = match (&event, &param) {
            (&"focus", Some(Param::Value(name))) => name == "FocusEvent",
            (&"blur", Some(Param::Value(name))) => name == "BlurEvent",
            (
                &"compositionstart" | &"compositionupdate" | &"compositionend"
                | &"compositioncancel",
                Some(Param::Value(name)),
            ) => name == "CompositionEvent",
            _ => false,
        };
        let call = if zero_argument {
            let payload = event_payload(event, root);
            quote! {{
                let mut zenui_zero_argument = #expression;
                #root::view::#constructor(move |_event: &mut #payload| zenui_zero_argument())
            }}
        } else {
            quote! { #root::view::#constructor(#expression) }
        };
        return Ok(if value_adapter {
            quote_spanned! {expression.span()=>
                {
                    #[allow(deprecated)]
                    let zenui_event_attr = #call;
                    zenui_event_attr
                }
            }
        } else {
            quote_spanned! {expression.span()=> #call }
        });
    }
    if let Some(suffix) = key.strip_prefix("data:") {
        return inline_style::lower_open_data_attribute(suffix, attribute, root);
    }
    // 其余键必须是词汇登记里的数据/语义属性；`class`、`style`、`style:*` 与 `data:*` 已在
    // 调用方或上面分流，不会到达这里。
    let attr_key = match AttrKey::from_name(&key) {
        Ok(key) => key,
        // 未登记的 `aria:*` 给出迁移指引，而不是把它当成普通未知属性。
        Err(_) if key.starts_with("aria:") => {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                aria_name_error(&key),
            ));
        }
        Err(error) => {
            return Err(syn::Error::new_spanned(&attribute.key, error.to_string()));
        }
    };
    // 角色与状态/名称等语义键使用独立的类型化值形状；数据键继续走
    // `keyed_attr`，其源码拼写保留在快照属性列表里。
    if attr_key == AttrKey::Role {
        return lower_role(attribute, root);
    }
    if attr_key.is_semantic() {
        return lower_semantic(attribute, attr_key, root);
    }
    let key_tokens = attr_key_tokens(attr_key, root);
    if matches!(
        attribute.possible_value,
        rstml::node::KeyedAttributeValue::None
    ) {
        if matches!(
            attr_key,
            AttrKey::Disabled
                | AttrKey::Inert
                | AttrKey::Persistent
                | AttrKey::Checked
                | AttrKey::Open
                | AttrKey::Multiline
                | AttrKey::HitTransparent
        ) {
            return Ok(quote_spanned! {attribute.span()=>
                #root::view::keyed_attr(#key, #key_tokens, #root::once(true))
            });
        }
        return Err(syn::Error::new_spanned(
            attribute,
            "view! attributes must have a value",
        ));
    }
    match literal_string(attribute) {
        Some(string) => Ok(quote! { #root::view::keyed_attr(#key, #key_tokens, #string) }),
        None => {
            let expression = expression(attribute)?;
            if let Some(literal) = bool_literal(expression) {
                // 布尔字面量是字面量数据位；显式 once 保留“快照”语义，
                // 变量/表达式仍必须自己选择 once 或读句柄。
                return Ok(quote_spanned! {literal.span()=>
                    #root::view::keyed_attr(#key, #key_tokens, #root::once(#literal))
                });
            }
            let value = if matches!(attr_key, AttrKey::Glyph | AttrKey::Mirror) {
                if closure_literal(expression).is_some() {
                    data_position(expression, root)?
                } else {
                    let inner = unbraced(expression);
                    quote! { #inner }
                }
            } else if closure_sugar_attribute(attr_key) {
                data_position(expression, root)?
            } else {
                quote! { #expression }
            };
            Ok(quote_spanned! {expression.span()=>
                #root::view::keyed_attr(#key, #key_tokens, #value)
            })
        }
    }
}

/// 属性键枚举值到宏根路径的 token。
fn attr_key_tokens(key: AttrKey, root: &syn::Path) -> TokenStream {
    let variant = match key {
        AttrKey::Value => quote! { Value },
        AttrKey::Checked => quote! { Checked },
        AttrKey::Disabled => quote! { Disabled },
        AttrKey::Inert => quote! { Inert },
        AttrKey::Persistent => quote! { Persistent },
        AttrKey::Role => quote! { Role },
        AttrKey::Id => quote! { Id },
        AttrKey::Dir => quote! { Dir },
        AttrKey::Type => quote! { Type },
        AttrKey::Name => quote! { Name },
        AttrKey::Glyph => quote! { Glyph },
        AttrKey::Mirror => quote! { Mirror },
        AttrKey::Alt => quote! { Alt },
        AttrKey::Handle => quote! { Handle },
        AttrKey::Multiline => quote! { Multiline },
        AttrKey::Rows => quote! { Rows },
        AttrKey::Placeholder => quote! { Placeholder },
        AttrKey::Password => quote! { Password },
        AttrKey::MaxLength => quote! { MaxLength },
        AttrKey::TabIndex => quote! { TabIndex },
        AttrKey::AccessKey => quote! { AccessKey },
        AttrKey::Label => quote! { Label },
        AttrKey::Pressed => quote! { Pressed },
        AttrKey::Highlighted => quote! { Highlighted },
        AttrKey::Indeterminate => quote! { Indeterminate },
        AttrKey::Selected => quote! { Selected },
        AttrKey::MultiSelectable => quote! { MultiSelectable },
        AttrKey::Expanded => quote! { Expanded },
        AttrKey::ReadOnly => quote! { ReadOnly },
        AttrKey::Required => quote! { Required },
        AttrKey::Invalid => quote! { Invalid },
        AttrKey::AriaDisabled => quote! { AriaDisabled },
        AttrKey::AriaHidden => quote! { AriaHidden },
        AttrKey::Busy => quote! { Busy },
        AttrKey::Atomic => quote! { Atomic },
        AttrKey::HasPopup => quote! { HasPopup },
        AttrKey::Current => quote! { Current },
        AttrKey::Live => quote! { Live },
        AttrKey::AutoComplete => quote! { AutoComplete },
        AttrKey::ValueText => quote! { ValueText },
        AttrKey::PosInSet => quote! { PosInSet },
        AttrKey::SetSize => quote! { SetSize },
        AttrKey::ValueMin => quote! { ValueMin },
        AttrKey::ValueMax => quote! { ValueMax },
        AttrKey::ValueStep => quote! { ValueStep },
        AttrKey::Level => quote! { Level },
        AttrKey::Orientation => quote! { Orientation },
        AttrKey::LabelledBy => quote! { LabelledBy },
        AttrKey::DescribedBy => quote! { DescribedBy },
        AttrKey::ErrorMessage => quote! { ErrorMessage },
        AttrKey::Controls => quote! { Controls },
        AttrKey::Owns => quote! { Owns },
        AttrKey::ActiveDescendant => quote! { ActiveDescendant },
        AttrKey::Anchor => quote! { Anchor },
        AttrKey::Modal => quote! { Modal },
        AttrKey::Open => quote! { Open },
        AttrKey::Side => quote! { Side },
        AttrKey::Align => quote! { Align },
        AttrKey::Offset => quote! { Offset },
        AttrKey::AlignOffset => quote! { AlignOffset },
        AttrKey::Collision => quote! { Collision },
        AttrKey::CollisionPadding => quote! { CollisionPadding },
        AttrKey::ArrowPadding => quote! { ArrowPadding },
        AttrKey::AnchorX => quote! { AnchorX },
        AttrKey::AnchorY => quote! { AnchorY },
        AttrKey::Frame => quote! { Frame },
        AttrKey::AnchorFacts => quote! { AnchorFacts },
        AttrKey::SlideFrom => quote! { SlideFrom },
        AttrKey::HitTransparent => quote! { HitTransparent },
        AttrKey::ColumnIndex => quote! { ColumnIndex },
        AttrKey::ColumnCount => quote! { ColumnCount },
        AttrKey::Sort => quote! { Sort },
    };
    quote! { #root::style::vocabulary::AttrKey::#variant }
}

/// 未登记 `aria:*` 的诊断：仅接受已登记的 WAI-ARIA 类型化语义属性。
fn aria_name_error(key: &str) -> String {
    format!(
        "unknown aria attribute `{key}`; use a registered typed ARIA attribute such as `aria:label`, `aria:disabled`, `aria:expanded`, `aria:selected`, `aria:haspopup`, `aria:live`, or `aria:current`"
    )
}

/// `role` 的字面量值：直接字符串字面量或单表达式块里的字符串字面量。
fn role_literal(attribute: &rstml::node::KeyedAttribute) -> Option<String> {
    if let Some(literal) = literal_string(attribute) {
        return Some(literal);
    }
    match unbraced(expression(attribute).ok()?) {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(string),
            ..
        }) => Some(string.value()),
        _ => None,
    }
}

/// 角色数据位置：登记字面量降为类型化 `Role`，其他表达式必须是 `Role`
/// 读源。字符串表达式不再接受，类型错误由 `IntoRoleRead` 的诊断给出。
fn lower_role(
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    if let Some(literal) = role_literal(attribute) {
        let role = Role::from_name(&literal)
            .map_err(|error| syn::Error::new_spanned(&attribute.key, error.to_string()))?;
        let role = vocabulary_role_tokens(role, root);
        return Ok(quote! { #root::view::semantic_role(#role) });
    }
    let expression = expression(attribute)?;
    if let Some(kind) = literal_kind(unbraced(expression)) {
        return Err(syn::Error::new_spanned(
            unbraced(expression),
            format!(
                "role expects a registered role name or a typed `Role`, not {kind}; use `role=\"dialog\"` or `Role::Dialog`"
            ),
        ));
    }
    Ok(quote_spanned! {expression.span()=>
        #root::view::semantic_role(#expression)
    })
}

/// 一条类型化语义属性；值形状在展开期按登记键选择。
fn lower_semantic(
    attribute: &rstml::node::KeyedAttribute,
    key: AttrKey,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    if matches!(
        attribute.possible_value,
        rstml::node::KeyedAttributeValue::None
    ) && matches!(
        key,
        AttrKey::Pressed
            | AttrKey::Highlighted
            | AttrKey::Indeterminate
            | AttrKey::Selected
            | AttrKey::MultiSelectable
            | AttrKey::Expanded
            | AttrKey::ReadOnly
            | AttrKey::Required
            | AttrKey::Invalid
            | AttrKey::Modal
            | AttrKey::AriaDisabled
            | AttrKey::AriaHidden
            | AttrKey::Busy
            | AttrKey::Atomic
    ) {
        let key_tokens = attr_key_tokens(key, root);
        return Ok(quote_spanned! {attribute.span()=>
            #root::view::semantic_state(#key_tokens, #root::once(true))
        });
    }
    let expression = expression(attribute)?;
    match key {
        AttrKey::Label => {
            reject_non_text_literal(key, expression)?;
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_label(#value)
            })
        }
        AttrKey::Modal => {
            let key_tokens = attr_key_tokens(key, root);
            if let Some(string) = literal_string(attribute) {
                if zenui_style::vocabulary::ModalMode::parse_attr(&string).is_none() {
                    return Err(syn::Error::new_spanned(
                        expression,
                        format!(
                            "invalid modal mode {string:?}; expected \"true\", \"full\", \"trap-focus\", \"pointer\", \"false\", or \"none\""
                        ),
                    ));
                }
                return Ok(quote_spanned! {expression.span()=>
                    #root::view::semantic_text(#key_tokens, #string)
                });
            }
            if let Some(literal) = bool_literal(expression) {
                return Ok(quote_spanned! {literal.span()=>
                    #root::view::semantic_state(#key_tokens, #root::once(#literal))
                });
            }
            if let Some(kind) = literal_kind(unbraced(expression)) {
                return Err(syn::Error::new_spanned(
                    unbraced(expression),
                    format!(
                        "modal expects a bool or mode string (\"full\" / \"trap-focus\" / \"pointer\" / \"none\"), not {kind}"
                    ),
                ));
            }
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_state(#key_tokens, #value)
            })
        }
        AttrKey::Pressed
        | AttrKey::Highlighted
        | AttrKey::Indeterminate
        | AttrKey::Selected
        | AttrKey::MultiSelectable
        | AttrKey::Expanded
        | AttrKey::ReadOnly
        | AttrKey::Required
        | AttrKey::Invalid
        | AttrKey::AriaDisabled
        | AttrKey::AriaHidden
        | AttrKey::Busy
        | AttrKey::Atomic => {
            let key_tokens = attr_key_tokens(key, root);
            if let Some(literal) = bool_literal(expression) {
                // 裸布尔与数据属性一致：显式 once 保留“快照”语义。
                return Ok(quote_spanned! {literal.span()=>
                    #root::view::semantic_state(#key_tokens, #root::once(#literal))
                });
            }
            if let Some(kind) = literal_kind(unbraced(expression)) {
                return Err(syn::Error::new_spanned(
                    unbraced(expression),
                    format!(
                        "{} expects a bool, not {kind}; use `true`, `once(true)` or a `Signal<bool>`",
                        key.name()
                    ),
                ));
            }
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_state(#key_tokens, #value)
            })
        }
        AttrKey::LabelledBy
        | AttrKey::DescribedBy
        | AttrKey::ErrorMessage
        | AttrKey::Controls
        | AttrKey::Owns
        | AttrKey::ActiveDescendant
        | AttrKey::Anchor => {
            // 关系目标只有元素引用：字符串、布尔、数字与闭包都不是身份，
            // 展开期直接拒绝，避免运行期按文本或结构猜测目标。
            let value = unbraced(expression);
            if let Some(kind) = literal_kind(value) {
                return Err(syn::Error::new_spanned(
                    value,
                    format!(
                        "{} expects an ElementRef, not {kind}; create one with element_ref() in component setup and pass the same handle",
                        key.name()
                    ),
                ));
            }
            if matches!(value, Expr::Closure(_)) {
                return Err(syn::Error::new_spanned(
                    value,
                    format!(
                        "{} expects an ElementRef, not a closure; bind the reference with a ref attribute and pass the handle",
                        key.name()
                    ),
                ));
            }
            let key_tokens = attr_key_tokens(key, root);
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_relation(#key_tokens, #value)
            })
        }
        AttrKey::HasPopup | AttrKey::Current => {
            let key_tokens = attr_key_tokens(key, root);
            if let Some(literal) = bool_literal(expression) {
                return Ok(quote_spanned! {literal.span()=>
                    #root::view::semantic_state(#key_tokens, #root::once(#literal))
                });
            }
            reject_non_text_literal(key, expression)?;
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_text(#key_tokens, #value)
            })
        }
        AttrKey::Orientation
        | AttrKey::Level
        | AttrKey::ValueMin
        | AttrKey::ValueMax
        | AttrKey::ValueStep
        | AttrKey::ColumnIndex
        | AttrKey::ColumnCount
        | AttrKey::Sort
        | AttrKey::Live
        | AttrKey::AutoComplete
        | AttrKey::ValueText
        | AttrKey::PosInSet
        | AttrKey::SetSize => {
            reject_non_text_literal(key, expression)?;
            let key_tokens = attr_key_tokens(key, root);
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_text(#key_tokens, #value)
            })
        }
        AttrKey::Role
        | AttrKey::Value
        | AttrKey::Checked
        | AttrKey::Disabled
        | AttrKey::Inert
        | AttrKey::Persistent
        | AttrKey::Id
        | AttrKey::Dir
        | AttrKey::Type
        | AttrKey::Name
        | AttrKey::Glyph
        | AttrKey::Mirror
        | AttrKey::Alt
        | AttrKey::Handle
        | AttrKey::Multiline
        | AttrKey::Rows
        | AttrKey::Placeholder
        | AttrKey::Password
        | AttrKey::MaxLength
        | AttrKey::TabIndex
        | AttrKey::AccessKey
        | AttrKey::Open
        | AttrKey::Side
        | AttrKey::Align
        | AttrKey::Offset
        | AttrKey::AlignOffset
        | AttrKey::Collision
        | AttrKey::CollisionPadding
        | AttrKey::ArrowPadding
        | AttrKey::AnchorX
        | AttrKey::AnchorY
        | AttrKey::Frame
        | AttrKey::SlideFrom
        | AttrKey::HitTransparent
        | AttrKey::AnchorFacts => unreachable!("data and role keys have dedicated paths"),
    }
}

/// 文本语义的数据位置；闭包字面量降为隐式 memo。
fn semantic_value(expression: &Expr, key: AttrKey, root: &syn::Path) -> syn::Result<TokenStream> {
    if closure_sugar_attribute(key) {
        data_position(expression, root)
    } else {
        Ok(quote! { #expression })
    }
}

/// 文本语义键拒绝除字符串之外的字面量；非字面量表达式交给类型检查。
fn reject_non_text_literal(key: AttrKey, expression: &Expr) -> syn::Result<()> {
    let expression = unbraced(expression);
    let Some(kind) = literal_kind(expression) else {
        return Ok(());
    };
    if kind == "a string literal" {
        return Ok(());
    }
    Err(syn::Error::new_spanned(
        expression,
        format!(
            "{} expects text, not {kind}; use a string literal or a `Read<String>` source",
            key.name()
        ),
    ))
}

/// 数据键与语义键闭包位置：`value`/`checked`/`disabled` 与文本/状态语义键
/// 把零参数闭包降为隐式 memo；`role`/`id`/`type` 只接受 read 句柄，关系键
/// 只接受 `ElementRef`，都不走闭包降级。
fn closure_sugar_attribute(key: AttrKey) -> bool {
    matches!(
        key,
        AttrKey::Value
            | AttrKey::Checked
            | AttrKey::Disabled
            | AttrKey::Inert
            | AttrKey::Persistent
            | AttrKey::Glyph
            | AttrKey::Mirror
    ) || (key.is_semantic()
        && !matches!(
            key,
            AttrKey::Role
                | AttrKey::LabelledBy
                | AttrKey::DescribedBy
                | AttrKey::ErrorMessage
                | AttrKey::Controls
                | AttrKey::Owns
                | AttrKey::ActiveDescendant
                | AttrKey::Anchor
        ))
}

/// 登记角色到宏根路径的 token；展开只引用根下的路径。
fn vocabulary_role_tokens(role: Role, root: &syn::Path) -> TokenStream {
    let variant = match role {
        Role::Presentation => quote! { Presentation },
        Role::None => quote! { None },
        Role::Button => quote! { Button },
        Role::Checkbox => quote! { Checkbox },
        Role::Radio => quote! { Radio },
        Role::Switch => quote! { Switch },
        Role::RadioGroup => quote! { RadioGroup },
        Role::Combobox => quote! { Combobox },
        Role::Listbox => quote! { Listbox },
        Role::Option => quote! { Option },
        Role::List => quote! { List },
        Role::ListItem => quote! { ListItem },
        Role::TabList => quote! { TabList },
        Role::Tab => quote! { Tab },
        Role::TabPanel => quote! { TabPanel },
        Role::Dialog => quote! { Dialog },
        Role::AlertDialog => quote! { AlertDialog },
        Role::Tooltip => quote! { Tooltip },
        Role::ProgressBar => quote! { ProgressBar },
        Role::Meter => quote! { Meter },
        Role::Slider => quote! { Slider },
        Role::SpinButton => quote! { SpinButton },
        Role::Separator => quote! { Separator },
        Role::Group => quote! { Group },
        Role::Toolbar => quote! { Toolbar },
        Role::Text => quote! { Text },
        Role::TextBox => quote! { TextBox },
        Role::Kbd => quote! { Kbd },
        Role::SearchBox => quote! { SearchBox },
        Role::Heading => quote! { Heading },
        Role::Status => quote! { Status },
        Role::Alert => quote! { Alert },
        Role::Tree => quote! { Tree },
        Role::TreeItem => quote! { TreeItem },
        Role::Table => quote! { Table },
        Role::Grid => quote! { Grid },
        Role::Row => quote! { Row },
        Role::Cell => quote! { Cell },
        Role::GridCell => quote! { GridCell },
        Role::RowHeader => quote! { RowHeader },
        Role::ColumnHeader => quote! { ColumnHeader },
        Role::ScrollView => quote! { ScrollView },
        Role::Image => quote! { Image },
        Role::Link => quote! { Link },
        Role::MenuBar => quote! { MenuBar },
        Role::Menu => quote! { Menu },
        Role::MenuItem => quote! { MenuItem },
        Role::MenuItemCheckbox => quote! { MenuItemCheckbox },
        Role::MenuItemRadio => quote! { MenuItemRadio },
        Role::Navigation => quote! { Navigation },
        Role::Region => quote! { Region },
        Role::Main => quote! { Main },
        Role::Spacer => quote! { Spacer },
    };
    quote! { #root::style::vocabulary::Role::#variant }
}

/// 闭包第一个参数的类型形状；用于兼容旧的按值 payload 与 `String`/`bool` 签名。
enum Param {
    Value(String),
    Reference,
}

fn closure_param(expression: &Expr) -> Option<Param> {
    let closure = closure_expression(expression)?;
    let syn::Pat::Type(typed) = closure.inputs.first()? else {
        return None;
    };
    match typed.ty.as_ref() {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| Param::Value(segment.ident.to_string())),
        syn::Type::Reference(reference) => match reference.elem.as_ref() {
            syn::Type::Path(_) => Some(Param::Reference),
            _ => None,
        },
        _ => None,
    }
}

/// 闭包字面量的参数个数；命名函数与其它表达式返回 `None`。
fn closure_arity(expression: &Expr) -> Option<usize> {
    closure_expression(expression).map(|closure| closure.inputs.len())
}

fn closure_expression(expression: &Expr) -> Option<&syn::ExprClosure> {
    match unbraced(expression) {
        Expr::Closure(closure) => Some(closure),
        Expr::Block(block) => match block.block.stmts.last()? {
            syn::Stmt::Expr(expr, _) => closure_expression(expr),
            _ => None,
        },
        _ => None,
    }
}

/// 事件槽的 `&mut` payload 类型；零参数闭包按它包装成 typed handler。
fn event_payload(event: &str, root: &syn::Path) -> TokenStream {
    match event {
        "click" | "click_capture" | "click_bubble" | "dblclick" => {
            quote! { #root::view::ClickEvent }
        }
        "contextmenu" | "contextmenu_capture" | "contextmenu_bubble" => {
            quote! { #root::view::ContextMenuEvent }
        }
        "input" => quote! { #root::view::InputEvent },
        "change" => quote! { #root::view::ChangeEvent },
        "submit" => quote! { #root::view::SubmitEvent },
        "reset" => quote! { #root::view::ResetEvent },
        "keydown" | "keydown_capture" | "keydown_bubble" | "keyup" | "keyup_capture"
        | "keyup_bubble" => quote! { #root::view::KeyEvent },
        "focus" | "focusin" => quote! { #root::view::FocusEvent },
        "blur" | "focusout" => quote! { #root::view::BlurEvent },
        "compositionstart" | "compositionupdate" | "compositionend" | "compositioncancel" => {
            quote! { #root::view::CompositionEvent }
        }
        "beforeinput" => quote! { #root::view::BeforeInputEvent },
        "copy" | "paste" | "cut" => quote! { #root::view::ClipboardEvent },
        "selectionchange" => quote! { #root::view::SelectionChangeEvent },
        "scroll" | "scrollend" => quote! { #root::view::ScrollEvent },
        "resize" => quote! { #root::view::ResizeEvent },
        "lostpointercapture" => quote! { #root::view::PointerEvent },
        "tap" | "longpress" | "panstart" | "panmove" | "panend" | "pancancel" | "pinchstart"
        | "pinchmove" | "pinchend" | "pinchcancel" => {
            quote! { #root::view::GestureEvent }
        }
        "anchorvisibility" => quote! { #root::view::AnchorVisibilityEvent },
        "anchorlost" => quote! { #root::view::AnchorLostEvent },
        "windowhidden" => quote! { #root::view::WindowHiddenEvent },
        "windowclosed" => quote! { #root::view::WindowClosedEvent },
        "enterfinished" => quote! { #root::view::EnterFinishedEvent },
        "exitfinished" => quote! { #root::view::ExitFinishedEvent },
        event if event.starts_with("pointer") => quote! { #root::view::PointerEvent },
        event if event.starts_with("wheel") => quote! { #root::view::WheelEvent },
        other => unreachable!("every supported event has a payload: {other}"),
    }
}
