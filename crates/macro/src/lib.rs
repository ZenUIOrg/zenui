//! `view!` 与 `component` 的过程宏实现（Tier 1）。
//!
//! 宏依赖 `zenui-style` 的编译期词表与 `zenui-css` 的 `css!` 块扫描器，生成
//! 宏根下的 `view::*`、`style::*` 与根类型/函数（`MountPlan`、`MountError`、
//! `MountResult`、`memo`、`once`）的绝对路径。默认宏根是 `::zenui` facade；
//! 内部 crate 用 `view! { root = ::zenui_runtime; … }` 或
//! `#[component(root = ::zenui_runtime)]` 显式指定自己的根，不需要
//! `extern crate … as zenui` 别名。宏不依赖 runtime、view、render、host 或
//! facade，也不在展开期执行用户代码；语法错误经 `syn::Error` 变成编译错误。
//! 展开产物里带进程级状态的地方只有 `zenui-style` 的驻留表调用
//! （`Sheet::interned_class_tokens`），以及 `#[component]` 声明的组件级作用域表
//! `static`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use proc_macro::TokenStream as TokenStream1;
use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use rstml::node::{
    KVAttributeValue, KeyedAttributeValue, Node, NodeAttribute, NodeBlock, NodeElement,
};
use syn::parse::{Parse, ParseStream};
use syn::{Block, Expr, FnArg, ItemFn, Pat, ReturnType, Stmt, Type, spanned::Spanned};
use zenui_style::vocabulary::{AttrKey, EventKey, Intrinsic, Role};

mod scope;
mod style;

use style::{ClassLowering, lower_class};

/// 把 `view!` 输入展开为挂载计划构造代码。
#[proc_macro]
pub fn view(input: TokenStream1) -> TokenStream1 {
    expand(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 把带 `#[component]` 的函数展开为挂载入口。
///
/// 函数体里的 `css!` 语句被收集成组件的作用域表（一张组件级的 `static`），函数体里
/// 的 `view!` 拿到这张表。作用域规则按 token 套用到函数体里每个宏调用与每条属性的
/// token 树：函数体语句与表达式里的 `view!`（包括嵌在其它宏 token 树与属性 token 树
/// 里的）都拿到这张表，已经在作用域里还手写 `scope = …` 前缀的 `view!` 是编译错误。
/// 嵌套 item（`fn`、`impl`、`const`、`static`、`mod` …）与 `macro_rules!` 定义体里的
/// `view!` 不在函数体的语句与表达式里，拿不到组件的作用域表，等同于写在组件之外；
/// 嵌在其它宏 token 树里、能交给 syn 的 item 解析器识别成 item 的 token 段也是这样。
/// `css!` 语句上带属性、或被带属性的语句或表达式包住，都是编译错误：属性宏先于
/// `cfg` 生效，属性不会被应用。
///
/// 注入是文本级的：`#[component]` 只看 token，不看别的宏展开成什么。item 位置的
/// 宏调用（`item! { … }`）在 token 层看不出它展开成语句、表达式还是 item，它捕获的
/// token 里的 `view!` 一律按函数体里的 `view!` 处理；把捕获的 token 展开成嵌套
/// item 的宏，因此会让其中的 `view!` 带着组件的作用域表。属性宏在 `#[component]`
/// 之后才展开，它捕获的 token 里的 `view!` 同样按函数体里的 `view!` 处理。
/// `r#view!` 与 `view!` 是同一个宏。
///
/// 校验与注入分开：函数体里每个宏调用与每条属性的 token 树都扫一遍，藏在任何深度的
/// `css!`（`view!` 模板、其它宏的 token 树、token 树里的 item、属性自己的 token 树）
/// 都是编译错误——作用域表收集不到它。`r#css!` 与 `css!` 是同一个宏；带属性的外层报
/// 属性诊断，token 树里 `#[…]` 之后的第一个括号组（到 `;` 为止）也算，属性自己的
/// token 树里的 `css!` 报位置诊断。校验不进语法树上的嵌套 item：它自带作用域，
/// 里面的 `css!` 由 `css!` 自己管，嵌套的 `#[component]` 各自收集自己的块。token
/// 树里的 item 不跳过：token 层看不出它展开成函数体的语句还是自带作用域的 item，
/// 所以由宏在函数体里拼出带 `css!` 的嵌套 `#[component]` 也会被拒绝。
/// `#[component]` 展开之后才由别的宏拼出来的 `css!` 语句也看不到；它展开时由
/// `css!` 自己报编译错误。
///
/// `#[component]` 只重写它看得见的 token：包裹宏要把 `view!` 调用本身留在输入
/// token 里（`$($tokens:tt)*`）；自己拼出 `view!` 调用的包裹宏展开出来的 `view!`
/// 拿不到作用域表。
#[proc_macro_attribute]
pub fn component(attribute: TokenStream1, item: TokenStream1) -> TokenStream1 {
    expand_component(attribute.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// `css!` 作用域样式表。
///
/// 它只允许作为 `#[component]` 函数体里的语句：`#[component]` 在展开期收集
/// 这些块、校验块结构并把它们声明的 class hook 合成组件的作用域表，再从
/// 函数体里移除。出现在其它位置的 `css!` 展开成编译错误；藏在函数体里任何宏
/// 调用或属性的 token 树里的 `css!` 在 `#[component]` 展开期报错，语法树上的嵌套
/// item 里的不归它管；语句上带属性、或被带属性的语句或表达式包住，也是编译错误。
/// `r#css!` 是同一个宏，按同样的规则处理。
///
/// 作用域表只给函数体语句与表达式里的 `view!`，包括嵌在其它宏 token 树与属性
/// token 树里的 `view!`；item 位置的宏调用（`item! { … }`）在 token 层看不出它展开
/// 成什么，它捕获的 token 里的 `view!` 也拿到这张表。嵌套 item（`fn`、`impl`、
/// `const`、`static`、`mod` …）与 `macro_rules!` 定义体里的 `view!` 拿不到它。
#[proc_macro]
pub fn css(input: TokenStream1) -> TokenStream1 {
    css_outside_component(input.into()).into()
}

/// `css!` 出现在 `#[component]` 之外时的编译错误。
fn css_outside_component(input: TokenStream) -> TokenStream {
    let span = input
        .into_iter()
        .next()
        .map_or_else(proc_macro2::Span::call_site, |tree| tree.span());
    syn::Error::new(
        span,
        "`css!` is only allowed as a statement inside a `#[component]` function; \
         `#[component]` hoists it into the component's scope sheet",
    )
    .to_compile_error()
}

/// 公共调用的默认宏根：facade 的绝对路径。
fn default_root() -> syn::Path {
    syn::parse_quote!(::zenui)
}

/// `view!` 的输入：可选的 `root = <path>;` 与 `scope = <path>;` 前缀与模板
/// （`r#root` 与 `root`、`r#scope` 与 `scope` 各是同一个名字）。
struct ViewInput {
    root: syn::Path,
    scope: Option<syn::Path>,
    nodes: TokenStream,
}

impl Parse for ViewInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut root = None;
        let mut scope = None;
        while let Some((name, path)) = parse_view_prefix(input)? {
            let slot = match name.as_str() {
                "root" => &mut root,
                _ => &mut scope,
            };
            if slot.is_some() {
                return Err(syn::Error::new(
                    input.span(),
                    format!("duplicate `{name} = <path>;` prefix"),
                ));
            }
            *slot = Some(path);
        }
        Ok(Self {
            root: root.unwrap_or_else(default_root),
            scope,
            nodes: input.parse()?,
        })
    }
}

/// 解析一个 `root = <path>;` 或 `scope = <path>;` 前缀；下一个 token 不是
/// 这种前缀时返回 `None`，交给 rstml。
fn parse_view_prefix(input: ParseStream<'_>) -> syn::Result<Option<(String, syn::Path)>> {
    if !input.peek(syn::Ident) {
        return Ok(None);
    }
    let fork = input.fork();
    let ident: syn::Ident = fork.parse()?;
    // `r#root` 与 `root`、`r#scope` 与 `scope` 各是同一个名字。
    let name = if scope::is_ident(&ident, "root") {
        "root"
    } else if scope::is_ident(&ident, "scope") {
        "scope"
    } else {
        return Ok(None);
    };
    if !fork.peek(syn::Token![=]) {
        return Ok(None);
    }
    let _: syn::Ident = input.parse()?;
    let _: syn::Token![=] = input.parse()?;
    // `root` 是宏根（crate 路径），`scope` 是一张 `Sheet` static 的路径。
    let example = if name == "root" {
        "::zenui"
    } else {
        "MY_SHEET"
    };
    let path = input.parse::<syn::Path>().map_err(|error| {
        syn::Error::new(
            error.span(),
            format!("`{name}` expects a path, e.g. `{name} = {example};`"),
        )
    })?;
    if !input.peek(syn::Token![;]) {
        return Err(syn::Error::new(
            input.span(),
            format!("`{name} = <path>;` must end with `;` before the view body"),
        ));
    }
    input.parse::<syn::Token![;]>()?;
    Ok(Some((name.to_string(), path)))
}

/// `#[component]` 的配置：空属性使用默认根，否则只接受 `root = <path>`
/// （`r#root` 是同一个名字）。
struct ComponentOptions {
    root: syn::Path,
}

impl Parse for ComponentOptions {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Ok(Self {
                root: default_root(),
            });
        }
        let ident: syn::Ident = input.parse().map_err(|error| {
            syn::Error::new(error.span(), "`#[component]` options are `root = <path>`")
        })?;
        if !scope::is_ident(&ident, "root") {
            return Err(syn::Error::new(
                ident.span(),
                format!(
                    "unknown `#[component]` option `{ident}`; only `root = <path>` is supported"
                ),
            ));
        }
        if !input.peek(syn::Token![=]) {
            return Err(syn::Error::new(
                ident.span(),
                "`root` expects `root = <path>`",
            ));
        }
        input.parse::<syn::Token![=]>()?;
        let path = input.parse::<syn::Path>().map_err(|error| {
            syn::Error::new(error.span(), "`root` expects a path, e.g. `root = ::zenui`")
        })?;
        if !input.is_empty() {
            return Err(input.error("unexpected tokens after `root = <path>`"));
        }
        Ok(Self { root: path })
    }
}

fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let ViewInput { root, scope, nodes } = syn::parse2(input)?;
    // 模板 token 流里嵌套的 `view!`（属性闭包、行 factory、子节点块）与外层
    // 模板属于同一个组件作用域；它们在 token 层拿到同一张表。
    let nodes = scope::inject_into_tokens(nodes, scope.as_ref())?;
    let nodes = rstml::parse2(nodes)?;
    let nodes = nodes
        .iter()
        .map(|node| lower_node(node, &root, scope.as_ref()))
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        ::core::result::Result::Ok(#root::view::MountPlan::new(::std::vec![#(#nodes),*]))
    })
}

fn lower_node(
    node: &Node,
    root: &syn::Path,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    match node {
        Node::Element(element) => lower_element(element, root, scope),
        Node::Text(text) => {
            let literal = text.value_string();
            Ok(quote! { #root::view::text_static(#literal) })
        }
        Node::Block(NodeBlock::ValidBlock(block)) => lower_block(block, root),
        other => Err(syn::Error::new_spanned(
            other,
            "view! does not implement comments, doctypes, raw text or dynamic fragments",
        )),
    }
}

fn lower_block(block: &Block, root: &syn::Path) -> syn::Result<TokenStream> {
    let Some(expression) = single_expression(block)? else {
        return Err(syn::Error::new_spanned(
            block,
            "view! text content expects one expression",
        ));
    };
    match expression {
        Expr::Lit(literal) if matches!(literal.lit, syn::Lit::Str(_)) => {
            Ok(quote_spanned! {literal.span()=>
                #root::view::text_static(#literal)
            })
        }
        expression => {
            let value = data_position(expression, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::child(#value)
            })
        }
    }
}

fn single_expression(block: &Block) -> syn::Result<Option<&Expr>> {
    if block.stmts.len() != 1 {
        return Ok(None);
    }
    let syn::Stmt::Expr(expression, None) = &block.stmts[0] else {
        return Ok(None);
    };
    Ok(Some(expression))
}

fn lower_element(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    let tag = element.name().to_string();
    match tag.as_str() {
        "Show" => lower_show(element, root, scope),
        "For" => lower_for(element, root),
        _ if tag.chars().next().is_some_and(char::is_uppercase) => {
            lower_component(element, &tag, root, scope)
        }
        _ => lower_intrinsic(element, &tag, root, scope),
    }
}

fn lower_intrinsic(
    element: &NodeElement<rstml::Infallible>,
    tag: &str,
    root: &syn::Path,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    // 小写标签只有词汇登记里的 intrinsic；`Show`/`For` 与组件已在分派前
    // 处理。未登记标签不再生成场景元素，而是指名报错。
    let intrinsic = Intrinsic::from_name(tag)
        .map_err(|error| syn::Error::new_spanned(element.name(), error.to_string()))?;
    let intrinsic_tokens = intrinsic_tokens(intrinsic, root);
    let mut attributes = Vec::new();
    let mut element_ref = None;
    let mut class_styles = None;
    let mut inline_styles = Vec::new();
    let mut class_seen = false;
    let mut style_names = Vec::new();
    let mut event_names = Vec::new();
    for attribute in element.attributes() {
        if let NodeAttribute::Attribute(attribute) = attribute {
            let key = attribute.key.to_string();
            // `ref` 不是数据属性：它绑定元素引用，不进入属性列表或快照属性。
            if key == "ref" {
                if element_ref.is_some() {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        "duplicate ref attribute",
                    ));
                }
                let expression = expression(attribute)?;
                if let Some(kind) = literal_kind(unbraced(expression)) {
                    return Err(syn::Error::new_spanned(
                        unbraced(expression),
                        format!("ref expects an ElementRef created in component setup, not {kind}"),
                    ));
                }
                element_ref = Some(quote_spanned! {expression.span()=> #expression });
                continue;
            }
            if key == "class" {
                if class_seen {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        "duplicate class attribute",
                    ));
                }
                class_seen = true;
                class_styles = Some(lower_class(attribute, root, scope.is_some())?);
                continue;
            }
            if key.starts_with("style:") {
                if style_names.contains(&key) {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        format!("duplicate style attribute `{key}`"),
                    ));
                }
                style_names.push(key.clone());
                inline_styles.push(lower_style(&key, attribute, root)?);
                continue;
            }
            if key.starts_with("on:") {
                if event_names.contains(&key) {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        format!("duplicate event handler `{key}`"),
                    ));
                }
                event_names.push(key);
            }
        }
        attributes.push(lower_attribute(attribute, root)?);
    }
    let children = element
        .children
        .iter()
        .map(|child| lower_node(child, root, scope))
        .collect::<syn::Result<Vec<_>>>()?;
    // `ref={handle}` 选择带引用的构造器；没有引用时保持原有构造路径。
    let (plain, styled, element_ref) = match element_ref {
        Some(element_ref) => (
            quote! { intrinsic_element_with_ref },
            quote! { intrinsic_styled_element_with_ref },
            quote! { , #element_ref },
        ),
        None => (
            quote! { intrinsic_element },
            quote! { intrinsic_styled_element },
            quote! {},
        ),
    };
    let class = class_styles.unwrap_or_default();
    let node = match &class.list {
        None if inline_styles.is_empty() => quote! {
            #root::view::#plain(
                #intrinsic_tokens #element_ref,
                ::std::vec![#(#attributes),*],
                ::std::vec![#(#children),*],
            )
        },
        list => {
            let class_styles = list
                .clone()
                .unwrap_or_else(|| quote! { #root::view::ClassList::empty() });
            quote! {
                #root::view::#styled(
                    #intrinsic_tokens #element_ref,
                    ::std::vec![#(#attributes),*],
                    #class_styles,
                    ::std::vec![#(#inline_styles),*],
                    ::std::vec![#(#children),*],
                )
            }
        }
    };
    Ok(scoped(&node, root, scope, &class))
}

/// 把节点包进作用域块。
///
/// 块里生成非工具类 token 的 const 断言，并给节点挂上作用域表与 class token
/// 表：作用域表引用 `#[component]` 声明的组件级 `static`，class token 表按内容
/// 驻留，节点块里不再声明任何 `static`。作用域表落在 components 原点，class
/// token 表落在 utilities 原点；组件与结构节点把两张表传给它们产出的顶层节点。
fn scoped(
    node: &TokenStream,
    root: &syn::Path,
    scope: Option<&syn::Path>,
    class: &ClassLowering,
) -> TokenStream {
    let sheet = quote! { #root::style::cascade::Sheet };
    // 作用域表是 `#[component]` 声明的组件级 static，函数体里每个 `view!` 根都引用
    // 同一张表；class token 表按内容驻留，token 相同的节点拿到同一张表。
    let hook_sheet = match scope {
        Some(path) => quote! { #path },
        None => quote! { #sheet::EMPTY },
    };
    let assertions = class.hooks.iter().map(|hook| {
        let message = format!(
            "class hook `{hook}` is not declared by any `css!` selector in this component; \
             declare it in a `css!` block or write a registered utility class",
        );
        quote_spanned! {class.span=>
            const _: () = assert!(#hook_sheet.declares_hook(#hook), #message);
        }
    });
    let node = if class.tokens.is_empty() {
        node.clone()
    } else {
        let tokens = &class.tokens;
        quote! {
            #root::view::PlanNode::with_caller_sheet(
                #node,
                #sheet::interned_class_tokens(&[#(#tokens),*]),
            )
        }
    };
    let node = match scope {
        Some(path) => quote! { #root::view::PlanNode::in_scope(#node, &#path) },
        None => node,
    };
    if scope.is_none() && class.tokens.is_empty() && class.hooks.is_empty() {
        return node;
    }
    quote! { { #(#assertions)* #node } }
}

/// intrinsic 枚举值到宏根路径的 token；展开只引用根下的路径。
fn intrinsic_tokens(intrinsic: Intrinsic, root: &syn::Path) -> TokenStream {
    let variant = match intrinsic {
        Intrinsic::View => quote! { View },
        Intrinsic::Form => quote! { Form },
        Intrinsic::Text => quote! { Text },
        Intrinsic::Button => quote! { Button },
        Intrinsic::Checkbox => quote! { Checkbox },
        Intrinsic::TextInput => quote! { TextInput },
        Intrinsic::Overlay => quote! { Overlay },
        Intrinsic::Icon => quote! { Icon },
        Intrinsic::Image => quote! { Image },
    };
    quote! { #root::style::vocabulary::Intrinsic::#variant }
}

/// 属性键枚举值到宏根路径的 token。
fn attr_key_tokens(key: AttrKey, root: &syn::Path) -> TokenStream {
    let variant = match key {
        AttrKey::Value => quote! { Value },
        AttrKey::Checked => quote! { Checked },
        AttrKey::Disabled => quote! { Disabled },
        AttrKey::Role => quote! { Role },
        AttrKey::Id => quote! { Id },
        AttrKey::Type => quote! { Type },
        AttrKey::Name => quote! { Name },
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
        AttrKey::ValueMin => quote! { ValueMin },
        AttrKey::ValueMax => quote! { ValueMax },
        AttrKey::ValueStep => quote! { ValueStep },
        AttrKey::Level => quote! { Level },
        AttrKey::Orientation => quote! { Orientation },
        AttrKey::LabelledBy => quote! { LabelledBy },
        AttrKey::DescribedBy => quote! { DescribedBy },
        AttrKey::Controls => quote! { Controls },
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

/// 把 `style:<property>` 降到对应的类型化构造器；属性名与字面量类型在展开期校验。
fn lower_style(
    key: &str,
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let (constructor, expected, example) = match key {
        "style:background" => (
            quote! { style_background },
            "a Color",
            "`Color::Token(ColorToken::Primary)` or `Color::Literal([r, g, b, a])`",
        ),
        "style:color" => (
            quote! { style_color },
            "a Color",
            "`Color::Token(ColorToken::Primary)` or `Color::Literal([r, g, b, a])`",
        ),
        "style:border-color" => (
            quote! { style_border_color },
            "a Color",
            "`Color::Token(ColorToken::Primary)` or `Color::Literal([r, g, b, a])`",
        ),
        "style:opacity" => (
            quote! { style_opacity },
            "an Opacity",
            "`Opacity::percent(50)`",
        ),
        "style:width" | "style:height" | "style:max-width" | "style:max-height" => {
            let constructor = match key {
                "style:width" => quote! { style_width },
                "style:height" => quote! { style_height },
                "style:max-width" => quote! { style_max_width },
                _ => quote! { style_max_height },
            };
            (constructor, "a Length", "`px(12.0)` or `em(1.5)`")
        }
        other => {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                format!("unsupported style property `{other}`"),
            ));
        }
    };
    let expression = unbraced(expression(attribute)?);
    reject_style_literal(key, expression, expected, example)?;
    let value = data_position(expression, root)?;
    Ok(quote_spanned! {expression.span()=>
        #root::view::#constructor(#value)
    })
}

/// 字面量无法转换成任何类型化样式值。这里给出自包含的展开期诊断，
/// 避免把 `Read`/`Into` 的内部 trait 错误与定义文件路径暴露给调用方。
fn reject_style_literal(
    key: &str,
    expression: &Expr,
    expected: &str,
    example: &str,
) -> syn::Result<()> {
    let Some(kind) = literal_kind(expression) else {
        return Ok(());
    };
    Err(syn::Error::new_spanned(
        expression,
        format!("{key} expects {expected}, not {kind}; use {example}"),
    ))
}

/// 识别字面量（含一元负号、括号与宏分组），返回面向用户的字面量种类。
fn literal_kind(expression: &Expr) -> Option<&'static str> {
    match expression {
        Expr::Lit(literal) => Some(match &literal.lit {
            syn::Lit::Str(_) => "a string literal",
            syn::Lit::ByteStr(_) => "a byte string literal",
            syn::Lit::CStr(_) => "a C string literal",
            syn::Lit::Byte(_) => "a byte literal",
            syn::Lit::Char(_) => "a character literal",
            syn::Lit::Int(_) => "an integer literal",
            syn::Lit::Float(_) => "a float literal",
            syn::Lit::Bool(_) => "a boolean literal",
            _ => "a literal",
        }),
        Expr::Paren(paren) => literal_kind(&paren.expr),
        Expr::Group(group) => literal_kind(&group.expr),
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => literal_kind(&unary.expr),
        _ => None,
    }
}

/// `style:width={value}` 的块表达式只包一层；直接传递内层表达式，
/// 避免生成代码触发 `unused_braces`。
fn unbraced(expression: &Expr) -> &Expr {
    if let Expr::Block(block) = expression
        && let [syn::Stmt::Expr(inner, None)] = block.block.stmts.as_slice()
    {
        inner
    } else {
        expression
    }
}

fn lower_attribute(attribute: &NodeAttribute, root: &syn::Path) -> syn::Result<TokenStream> {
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
            "keydown" => quote! { on_keydown },
            "keydown_capture" => quote! { on_keydown_capture },
            "keydown_bubble" => quote! { on_keydown_bubble },
            "focus" if matches!(&param, Some(Param::Value(name)) if name == "FocusEvent") => {
                quote! { on_focus_value }
            }
            "focus" => quote! { on_focus },
            "blur" if matches!(&param, Some(Param::Value(name)) if name == "BlurEvent") => {
                quote! { on_blur_value }
            }
            "blur" => quote! { on_blur },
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
    // 其余键必须是词汇登记里的数据/语义属性；`class` 与 `style:*` 已在
    // 调用方分流，不会到达这里。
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
            let value = if closure_sugar_attribute(attr_key) {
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

/// 未登记 `aria:*` 的迁移诊断：已知的 ARIA 拼写只有名称与按下状态，
/// 其余语义使用不带前缀的类型化键。
fn aria_name_error(key: &str) -> String {
    format!(
        "unknown aria attribute `{key}`; only `aria:label` and `aria:pressed` map to typed semantics, other state uses typed keys such as `selected`, `expanded` or `level`"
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
    let expression = expression(attribute)?;
    match key {
        AttrKey::Label => {
            reject_non_text_literal(key, expression)?;
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_label(#value)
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
        | AttrKey::Modal => {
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
        | AttrKey::Controls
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
        AttrKey::Orientation
        | AttrKey::Level
        | AttrKey::ValueMin
        | AttrKey::ValueMax
        | AttrKey::ValueStep
        | AttrKey::ColumnIndex
        | AttrKey::ColumnCount
        | AttrKey::Sort => {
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
        | AttrKey::Id
        | AttrKey::Type
        | AttrKey::Name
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
    matches!(key, AttrKey::Value | AttrKey::Checked | AttrKey::Disabled)
        || (key.is_semantic()
            && !matches!(
                key,
                AttrKey::Role
                    | AttrKey::LabelledBy
                    | AttrKey::DescribedBy
                    | AttrKey::Controls
                    | AttrKey::ActiveDescendant
                    | AttrKey::Anchor
            ))
}

/// 登记角色到宏根路径的 token；展开只引用根下的路径。
fn vocabulary_role_tokens(role: Role, root: &syn::Path) -> TokenStream {
    let variant = match role {
        Role::Presentation => quote! { Presentation },
        Role::Button => quote! { Button },
        Role::Checkbox => quote! { Checkbox },
        Role::Radio => quote! { Radio },
        Role::Switch => quote! { Switch },
        Role::RadioGroup => quote! { RadioGroup },
        Role::Combobox => quote! { Combobox },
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
        Role::Separator => quote! { Separator },
        Role::Group => quote! { Group },
        Role::Toolbar => quote! { Toolbar },
        Role::Text => quote! { Text },
        Role::Kbd => quote! { Kbd },
        Role::SearchBox => quote! { SearchBox },
        Role::Heading => quote! { Heading },
        Role::Status => quote! { Status },
        Role::Alert => quote! { Alert },
        Role::Tree => quote! { Tree },
        Role::TreeItem => quote! { TreeItem },
        Role::Table => quote! { Table },
        Role::Row => quote! { Row },
        Role::Cell => quote! { Cell },
        Role::RowHeader => quote! { RowHeader },
        Role::ColumnHeader => quote! { ColumnHeader },
        Role::ScrollView => quote! { ScrollView },
        Role::Image => quote! { Image },
        Role::Link => quote! { Link },
        Role::Menu => quote! { Menu },
        Role::MenuItem => quote! { MenuItem },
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
        "keydown" | "keydown_capture" | "keydown_bubble" => quote! { #root::view::KeyEvent },
        "focus" => quote! { #root::view::FocusEvent },
        "blur" => quote! { #root::view::BlurEvent },
        "compositionstart" | "compositionupdate" | "compositionend" | "compositioncancel" => {
            quote! { #root::view::CompositionEvent }
        }
        "tap" | "longpress" | "panstart" | "panmove" | "panend" | "pancancel" | "pinchstart"
        | "pinchmove" | "pinchend" | "pinchcancel" => {
            quote! { #root::view::GestureEvent }
        }
        "anchorvisibility" => quote! { #root::view::AnchorVisibilityEvent },
        "anchorlost" => quote! { #root::view::AnchorLostEvent },
        "windowhidden" => quote! { #root::view::WindowHiddenEvent },
        "windowclosed" => quote! { #root::view::WindowClosedEvent },
        event if event.starts_with("pointer") => quote! { #root::view::PointerEvent },
        event if event.starts_with("wheel") => quote! { #root::view::WheelEvent },
        other => unreachable!("every supported event has a payload: {other}"),
    }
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

/// 数据位置的闭包字面量在挂载时按位置表降为隐式 `memo`。
///
/// 只认字面闭包本身；带语句或多语句的块保持原表达式，交给类型检查。
/// 闭包按 `move` 捕获：`memo` 要求 `'static`，而句柄（Signal/Memo/Field）
/// 是 `Copy`，移动捕获后仍可在其他位置使用。
fn data_position(expression: &Expr, root: &syn::Path) -> syn::Result<TokenStream> {
    let Some(closure) = closure_literal(expression) else {
        return Ok(quote! { #expression });
    };
    if !closure.inputs.is_empty() {
        return Err(syn::Error::new_spanned(
            closure,
            "data-position closures take no arguments; use `on:*` for event payloads",
        ));
    }
    let mut closure = closure.clone();
    closure.capture = Some(syn::token::Move::default());
    Ok(quote_spanned! {expression.span()=>
        #root::memo(#closure)
    })
}

/// 严格匹配闭包字面量：只解一层单表达式块，不进入多语句块。
fn closure_literal(expression: &Expr) -> Option<&syn::ExprClosure> {
    match unbraced(expression) {
        Expr::Closure(closure) => Some(closure),
        _ => None,
    }
}

/// `{true}` 与裸 `true` 都是布尔字面量；其他表达式返回 `None`。
fn bool_literal(expression: &Expr) -> Option<syn::LitBool> {
    match unbraced(expression) {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Bool(value),
            ..
        }) => Some(value.clone()),
        _ => None,
    }
}

pub(crate) fn literal_string(attribute: &rstml::node::KeyedAttribute) -> Option<String> {
    match &attribute.possible_value {
        KeyedAttributeValue::Value(value) => match &value.value {
            KVAttributeValue::Expr(Expr::Lit(literal)) => match &literal.lit {
                syn::Lit::Str(string) => Some(string.value()),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn expression(attribute: &rstml::node::KeyedAttribute) -> syn::Result<&Expr> {
    match &attribute.possible_value {
        KeyedAttributeValue::Value(value) => match &value.value {
            KVAttributeValue::Expr(expression) => Ok(expression),
            _ => Err(syn::Error::new_spanned(
                value,
                "view! attributes must be Rust expressions",
            )),
        },
        _ => Err(syn::Error::new_spanned(
            attribute,
            "view! attributes must have a value",
        )),
    }
}

/// `attr={expr}` 解析为单表达式块；取出尾部表达式，让 `&expr` 借用变量本身，
/// 而不是把变量移动进块临时值。带语句的块保持原样。
fn block_tail(expression: &Expr) -> &Expr {
    let Expr::Block(block) = expression else {
        return expression;
    };
    if block.label.is_some() || block.block.stmts.len() != 1 {
        return expression;
    }
    match &block.block.stmts[0] {
        Stmt::Expr(tail, None) => tail,
        _ => expression,
    }
}

fn lower_component(
    element: &NodeElement<rstml::Infallible>,
    tag: &str,
    root: &syn::Path,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    let mut setters = Vec::new();
    let mut class_seen = false;
    let mut class = ClassLowering::default();
    for attribute in element.attributes() {
        let NodeAttribute::Attribute(attribute) = attribute else {
            return Err(syn::Error::new_spanned(
                attribute,
                "view! does not implement spread attributes",
            ));
        };
        let key_text = attribute.key.to_string();
        if key_text == "ref" {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                "`ref` binds intrinsic elements; a component exposes refs through its own props",
            ));
        }
        if key_text == "class" {
            if class_seen {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    "duplicate class attribute",
                ));
            }
            class_seen = true;
            // 组件的 class 与 intrinsic 走同一套降级：字面量在展开期校验，表达式
            // 位置只接受能转成 `ClassList` 的类型；配方与调用方 class 的合并顺序
            // 由组件决定。
            class = lower_class(attribute, root, scope.is_some())?;
            if let Some(list) = &class.list {
                setters.push(quote! { .class(#list) });
            }
            continue;
        }
        let key = format_ident!("{}", key_text);
        if let Some(string) = literal_string(attribute) {
            setters.push(quote! { .#key(#string) });
        } else {
            let expression = expression(attribute)?;
            setters.push(quote_spanned! {expression.span()=> .#key(#expression) });
        }
    }
    let component = format_ident!("{tag}");
    let label = tag;
    let children = if element.children.is_empty() {
        quote! {}
    } else {
        let plan = children_plan(element, root, scope)?;
        quote! { .children(#plan) }
    };
    let node = quote! {
        #root::view::component(#label, move || {
            #component::builder() #(#setters)* #children .mount()
        })
    };
    Ok(scoped(&node, root, scope, &class))
}

fn lower_show(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    let mut when = None;
    let mut fallback = None;
    for attribute in element.attributes() {
        let NodeAttribute::Attribute(attribute) = attribute else {
            return Err(syn::Error::new_spanned(
                attribute,
                "Show does not implement spread attributes",
            ));
        };
        match attribute.key.to_string().as_str() {
            "when" => when = Some(expression(attribute)?),
            "fallback" => fallback = Some(expression(attribute)?),
            other => {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    format!("unsupported Show attribute `{other}`"),
                ));
            }
        }
    }
    let when = when.ok_or_else(|| syn::Error::new_spanned(element.name(), "Show needs `when`"))?;
    let when = match bool_literal(when) {
        Some(literal) => quote! { #root::once(#literal) },
        None => data_position(when, root)?,
    };
    let then = children_plan(element, root, scope)?;
    let fallback = match fallback {
        Some(expression) => quote! {
            ::core::option::Option::Some(::core::convert::Into::into(#expression))
        },
        None => quote! { ::core::option::Option::None },
    };
    Ok(quote_spanned! {element.span()=>
        #root::view::show(#when, #then, #fallback)
    })
}

fn lower_for(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let mut each = None;
    let mut key = None;
    let mut row_height = None;
    let mut store = None;
    for attribute in element.attributes() {
        let NodeAttribute::Attribute(attribute) = attribute else {
            return Err(syn::Error::new_spanned(
                attribute,
                "For does not implement spread attributes",
            ));
        };
        let name = attribute.key.to_string();
        let slot = match name.as_str() {
            "each" => &mut each,
            "key" => &mut key,
            "row-height" => &mut row_height,
            "store" => &mut store,
            other => {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    format!("unsupported For attribute `{other}`"),
                ));
            }
        };
        if slot.replace(expression(attribute)?).is_some() {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                format!("duplicate For attribute `{name}`"),
            ));
        }
    }
    let each = each.ok_or_else(|| syn::Error::new_spanned(element.name(), "For needs `each`"))?;
    let key = key.ok_or_else(|| syn::Error::new_spanned(element.name(), "For needs `key`"))?;
    if element.children.len() != 1 {
        return Err(syn::Error::new_spanned(
            element.name(),
            "For expects one row factory child",
        ));
    }
    let Node::Block(NodeBlock::ValidBlock(block)) = &element.children[0] else {
        return Err(syn::Error::new_spanned(
            &element.children[0],
            "For expects one row factory closure",
        ));
    };
    let Some(Expr::Closure(_)) = single_expression(block)? else {
        return Err(syn::Error::new_spanned(
            block,
            "For expects one row factory closure",
        ));
    };
    Ok(match (store, row_height) {
        (Some(store), Some(row_height)) => {
            let store = block_tail(store);
            quote_spanned! {element.span()=>
                #root::view::for_each_windowed(
                    #root::view::for_source(&#store, #each),
                    #key,
                    #row_height,
                    #block,
                )
            }
        }
        (Some(store), None) => {
            let store = block_tail(store);
            quote_spanned! {element.span()=>
                #root::view::for_each(
                    #root::view::for_source(&#store, #each),
                    #key,
                    #block,
                )
            }
        }
        (None, Some(row_height)) => quote_spanned! {element.span()=>
            #root::view::for_each_windowed(#each, #key, #row_height, #block)
        },
        (None, None) => quote_spanned! {element.span()=>
            #root::view::for_each(#each, #key, #block)
        },
    })
}

fn children_plan(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    let nodes = element
        .children
        .iter()
        .map(|child| lower_node(child, root, scope))
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        move || ::core::result::Result::Ok(
            #root::view::MountPlan::new(::std::vec![#(#nodes),*])
        )
    })
}

fn expand_component(attribute: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let ComponentOptions { root } = syn::parse2(attribute)?;
    let mut function: ItemFn = syn::parse2(item)?;
    if !function.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &function.sig.generics,
            "#[component] does not support generic parameters",
        ));
    }
    if let ReturnType::Type(_, ty) = &function.sig.output
        && !matches!(&**ty, Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == "MountResult"))
    {
        return Err(syn::Error::new_spanned(
            ty,
            "#[component] expects a MountResult<MountPlan> return type",
        ));
    }

    let name = &function.sig.ident;
    let visibility = &function.vis;
    let builder_name = format_ident!("{name}Builder");
    let render_name = format_ident!("__zenui_render_{name}");
    // 组件的 rustdoc 属于生成的类型；函数头本身被替换，文档必须搬到
    // 组件结构上，否则 `deny(missing_docs)` 的内部 crate 无法公开组件。
    let docs = function
        .attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("doc"));

    let mut fields = Vec::new();
    let mut defaults = Vec::new();
    let mut setters = Vec::new();
    let mut arguments = Vec::new();
    let mut parameters = Vec::new();
    for input in &function.sig.inputs {
        let FnArg::Typed(argument) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "#[component] does not accept a receiver",
            ));
        };
        let Pat::Ident(pattern) = &*argument.pat else {
            return Err(syn::Error::new_spanned(
                &argument.pat,
                "#[component] parameters must be identifiers",
            ));
        };
        let optional = optional_param(argument)?;
        let field = format_ident!("{}", pattern.ident);
        let field_type = builder_type(&argument.ty)?;
        fields.push(quote! { #field: ::core::option::Option<#field_type> });
        defaults.push(quote! { #field: ::core::option::Option::None });
        setters.push(quote! {
            pub fn #field(mut self, value: impl ::core::convert::Into<#field_type>) -> Self {
                self.#field = ::core::option::Option::Some(value.into());
                self
            }
        });
        let pat = &argument.pat;
        let ty = &argument.ty;
        parameters.push(quote! { #pat: #ty });
        arguments.push(if optional {
            quote! { self.#field.unwrap_or_default() }
        } else {
            quote! {
                self.#field.ok_or_else(|| #root::MountError::missing_prop(stringify!(#field)))?
            }
        });
    }

    // 函数体里的 `css!` 语句在展开期合成组件的作用域表并从函数体移除；
    // 有 `css!` 时每个 `view!` 都拿到这张表。
    let scope = scope::rewrite_component_body(&mut function.block, &root)?;
    let body = &function.block;
    Ok(quote! {
        #(#docs)*
        #visibility struct #name;

        // 生成的 builder 是组件宏的固定 API 面；作者写的文档落在组件结构上。
        #[allow(missing_docs)]
        #[allow(non_camel_case_types)]
        #visibility struct #builder_name {
            #(#fields),*
        }

        #[allow(missing_docs)]
        impl #name {
            pub fn builder() -> #builder_name {
                #builder_name { #(#defaults),* }
            }
        }

        #[allow(missing_docs)]
        impl #builder_name {
            #(#setters)*

            pub fn mount(self) -> #root::MountResult<#root::MountPlan> {
                #render_name(#(#arguments),*)
            }
        }

        fn #render_name(#(#parameters),*) -> #root::MountResult<#root::MountPlan> {
            #scope
            #body
        }
    })
}

fn builder_type(ty: &Type) -> syn::Result<Type> {
    if let Type::ImplTrait(impl_trait) = ty {
        if impl_trait.bounds.len() == 1
            && let syn::TypeParamBound::Trait(bound) = &impl_trait.bounds[0]
            && bound
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "Into")
            && let syn::PathArguments::AngleBracketed(arguments) =
                &bound.path.segments.last().unwrap().arguments
            && arguments.args.len() == 1
            && let syn::GenericArgument::Type(inner) = &arguments.args[0]
        {
            return Ok(inner.clone());
        }
        return Err(syn::Error::new_spanned(
            ty,
            "#[component] supports only `impl Into<T>` parameters",
        ));
    }
    Ok(ty.clone())
}

/// 参数是否标注 `#[optional]`；其它参数属性一律拒绝，避免被静默忽略。
///
/// 可选参数在 builder 省略时取 `Default::default()`，因此它们的类型必须实现
/// `Default`；必需参数仍然在挂载期报 `missing_prop`。
fn optional_param(argument: &syn::PatType) -> syn::Result<bool> {
    let mut optional = false;
    for attribute in &argument.attrs {
        if attribute.path().is_ident("optional") {
            optional = true;
        } else {
            return Err(syn::Error::new_spanned(
                attribute,
                "#[component] parameters accept only the `optional` attribute",
            ));
        }
    }
    Ok(optional)
}

#[cfg(test)]
mod tests;
