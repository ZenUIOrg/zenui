//! `view!` 与 `component` 的过程宏实现（Tier 1）。
//!
//! 宏依赖 `zenui-style` 的编译期词表与级联、`zenui-css` 的统一词法还原与
//! `zenui-tailwind` 的静态类降级，生成宏根下的 `view::*`、`style::*` 与根类型/函数
//! （`MountPlan`、`MountError`、`MountResult`、`memo`、`once`）的绝对路径。默认宏根是
//! `::zenui` facade；内部 crate 用 `view! { root = ::zenui_runtime; … }` 或
//! `#[component(root = ::zenui_runtime)]` 显式指定自己的根，不需要
//! `extern crate … as zenui` 别名。宏不依赖 runtime、view、render、host 或
//! facade，也不在展开期执行用户代码；语法错误经 `syn::Error` 变成编译错误。
//! 展开产物里带进程级状态的地方只有 `zenui-style` 的驻留表调用
//! （`Sheet::interned_static_sheet` / `Sheet::interned_class_tokens`）、
//! `#[component]` 声明的组件级作用域表与懒编译缓存 `static`，以及 `view!` / `recipe!`
//! 调用点为静态类、内联样式与块级样式表生成的 `OnceLock` 缓存 `static`。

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
use zenui_style::vocabulary::Intrinsic;

mod attr;
mod css_block;
mod icon_svg;
mod inline_style;
mod scope;
mod style;

use attr::lower_attribute;
use style::{ClassLowering, lower_class};

/// 编译期将内联 `<svg>` 源码编译为零链接开销的 `IconGlyph` 常量表达式。
///
/// 支持可选前置项 `root = <path>;`、`name = "...";`、`rtl_mirror = true|false;`。
#[proc_macro]
pub fn icon_svg(input: TokenStream1) -> TokenStream1 {
    icon_svg::expand_icon_svg(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 编译期将相对 `CARGO_MANIFEST_DIR` 的 `.svg` 文件编译为 `IconGlyph` 常量表达式，
/// 并通过 `include_bytes!` 自动触发 Cargo 增量重建。
///
/// 支持可选前置项 `root = <path>;`、`name = "...";`、`rtl_mirror = true|false;`。
#[proc_macro]
pub fn icon_file(input: TokenStream1) -> TokenStream1 {
    icon_svg::expand_icon_file(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 把 `view!` 输入展开为挂载计划构造代码。
#[proc_macro]
pub fn view(input: TokenStream1) -> TokenStream1 {
    expand(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 编译期把 Tailwind 4.3.5 / shadcn 类名字符串下沉为 `&'static Sheet`（供 `PartContext::sheet` 复用）。
///
/// 支持可选的 `root = <path>;` 前缀与一个或多个以逗号分隔的字符串字面量：
/// `recipe!("flex items-center gap-2")` 或 `recipe!(root = ::zenui_runtime; "bg-primary", "text-primary-foreground")`。
#[proc_macro]
pub fn recipe(input: TokenStream1) -> TokenStream1 {
    expand_recipe(input.into())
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

struct RecipeInput {
    root: syn::Path,
    span: proc_macro2::Span,
    text: String,
}

impl Parse for RecipeInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut root = None;
        if let Some((name, path)) = parse_view_prefix(input)? {
            if name != "root" {
                return Err(syn::Error::new(
                    input.span(),
                    "`recipe!` only accepts an optional `root = <path>;` prefix",
                ));
            }
            root = Some(path);
        }
        let mut parts = Vec::new();
        let mut first_span = None;
        while !input.is_empty() {
            let lit: syn::LitStr = input.parse()?;
            if first_span.is_none() {
                first_span = Some(lit.span());
            }
            parts.push(lit.value());
            if input.peek(syn::Token![,]) {
                let _: syn::Token![,] = input.parse()?;
            } else {
                break;
            }
        }
        if !input.is_empty() {
            return Err(input.error("expected string literal or end of `recipe!` input"));
        }
        let span = first_span.unwrap_or_else(proc_macro2::Span::call_site);
        Ok(Self {
            root: root.unwrap_or_else(default_root),
            span,
            text: parts.join(" "),
        })
    }
}

fn expand_recipe(input: TokenStream) -> syn::Result<TokenStream> {
    #[cfg(test)]
    tests::clear_recorded_ir();
    let RecipeInput { root, span, text } = syn::parse2(input)?;
    let found = style::tokens_with_offsets(&text);
    let tokens: Vec<String> = found.iter().map(|(_, t)| (*t).to_owned()).collect();
    if tokens.is_empty() {
        return Ok(quote! { &#root::style::cascade::Sheet::EMPTY });
    }
    let lowered =
        inline_style::lower_tailwind_class_sheet(&text, &found, &tokens, &root, false, span)?;
    Ok(lowered.sheet_expr)
}

fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    #[cfg(test)]
    tests::clear_recorded_ir();
    let ViewInput { root, scope, nodes } = syn::parse2(input)?;
    // 模板 token 流里嵌套的 `view!`（属性闭包、行 factory、子节点块）与外层
    // 模板属于同一个组件作用域与 `root`；它们在 token 层拿到同一张表。
    let root_override = (root != default_root()).then_some(&root);
    let nodes = scope::inject_into_tokens(nodes, scope.as_ref(), root_override)?;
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

fn is_component_tag(tag: &str) -> bool {
    tag.rsplit("::")
        .next()
        .and_then(|seg| seg.chars().next())
        .is_some_and(char::is_uppercase)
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
        _ if is_component_tag(&tag) => lower_component(element, &tag, root, scope),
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
    let mut part_ctx: Option<TokenStream> = None;
    let mut class_styles = None;
    let mut css_styles: Vec<(String, TokenStream)> = Vec::new();
    let mut leading_static_style_blobs: Vec<TokenStream> = Vec::new();
    let mut raw_style: Option<TokenStream> = None;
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
                let inner = unbraced(expression);
                element_ref = Some(quote_spanned! {expression.span()=> #inner });
                continue;
            }
            if key == "part" {
                if part_ctx.is_some() {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        "duplicate part attribute",
                    ));
                }
                let expr = expression(attribute)?;
                let inner = unbraced(expr);
                part_ctx = Some(quote_spanned! {expr.span()=> #inner });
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
            if key == "style" {
                if raw_style.is_some() {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        "duplicate style attribute",
                    ));
                }
                raw_style = Some(inline_style::lower_raw_style(attribute, root)?);
                continue;
            }
            if let Some(prop_name) = key.strip_prefix("style:") {
                if style_names.contains(&key) {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        format!("duplicate style attribute `{key}`"),
                    ));
                }
                style_names.push(key.clone());
                match lower_general_css_style(prop_name, attribute, root)? {
                    LoweredCssStyle::StaticBlob(None) => {}
                    LoweredCssStyle::StaticBlob(Some((expr, _))) if css_styles.is_empty() => {
                        leading_static_style_blobs.push(expr);
                    }
                    LoweredCssStyle::StaticBlob(Some((_, required_caps))) => {
                        let lit = literal_string(attribute).expect("static blob came from literal");
                        let cap_assert = inline_style::emit_target_caps_assert(
                            root,
                            required_caps,
                            attribute.span(),
                        );
                        css_styles.push((prop_name.to_owned(), quote! { { #cap_assert #lit } }));
                    }
                    LoweredCssStyle::DynamicExpr(val) => {
                        css_styles.push((prop_name.to_owned(), val));
                    }
                }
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
    // `ref={handle}` 选择带引用的构造器；没有引用时使用普通 intrinsic 构造路径。
    let (plain, element_ref) = match element_ref {
        Some(element_ref) => (
            quote! { intrinsic_element_with_ref },
            quote! { , #element_ref },
        ),
        None => (quote! { intrinsic_element }, quote! {}),
    };
    let class = class_styles.unwrap_or_default();
    let node = quote! {
        #root::view::#plain(
            #intrinsic_tokens #element_ref,
            ::std::vec![#(#attributes),*],
            ::std::vec![#(#children),*],
        )
    };
    let node = if let Some(dyn_expr) = &class.dynamic_expr {
        quote! { #root::view::PlanNode::with_class_input(#node, #dyn_expr) }
    } else {
        node
    };
    let mut node = if let Some(inline_expr) = &raw_style {
        quote! { #root::view::PlanNode::with_inline_decls_result(#node, #inline_expr) }
    } else {
        node
    };
    for blob_expr in &leading_static_style_blobs {
        node = quote! { #root::view::PlanNode::with_inline_decls_result(#node, #blob_expr) };
    }
    for (prop_name, val_expr) in &css_styles {
        node = quote! { #root::view::PlanNode::with_css_style(#node, #prop_name, #val_expr) };
    }
    let node = scoped(&node, root, scope, &class);
    let node = if let Some(part) = part_ctx {
        quote! { #root::view::PartContext::apply_to(#part, #node)? }
    } else {
        node
    };
    Ok(node)
}

/// 把节点包进作用域块。
///
/// 块里生成非工具类 token 的 const 断言，并给节点挂上作用域表与 class token
/// 表：作用域表引用 `#[component]` 声明的组件级 `static`，静态 class token 表经
/// 调用点 `OnceLock` 缓存并按内容驻留。作用域表落在 components 原点，class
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
    let node = if let Some(compiled) = &class.compiled_sheet {
        quote! {
            #root::view::PlanNode::with_caller_sheet(#node, #compiled)
        }
    } else if class.tokens.is_empty() {
        node.clone()
    } else {
        let tokens = &class.tokens;
        quote! {
            #root::view::PlanNode::with_caller_sheet(
                #node,
                {
                    static __ZENUI_CLASS_TOKENS_SHEET: ::std::sync::OnceLock<&'static #sheet> =
                        ::std::sync::OnceLock::new();
                    *__ZENUI_CLASS_TOKENS_SHEET.get_or_init(|| {
                        #sheet::interned_class_tokens(&[#(#tokens),*])
                    })
                },
            )
        }
    };
    let node = match scope {
        Some(path) => quote! { #root::view::PlanNode::in_scope(#node, &#path) },
        None => node,
    };
    if scope.is_none()
        && class.tokens.is_empty()
        && class.compiled_sheet.is_none()
        && class.hooks.is_empty()
    {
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

enum LoweredCssStyle {
    /// 编译期已校验并生成 `StaticInlineDecls`（`ZCT1`）常量的静态字面量与能力掩码（空/纯空白为 `None`）。
    StaticBlob(Option<(TokenStream, u32)>),
    /// 运行期类型化或响应式表达式。
    DynamicExpr(TokenStream),
}

/// 把通用 `style:--<custom>` 或任意受支持 CSS 属性 `style:<prop>` 降级为编译期 `ZCT1` 常量或响应式 CSS 值。
fn lower_general_css_style(
    prop_name: &str,
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<LoweredCssStyle> {
    let status = zenui_style::cascade::CapabilityMatrix::CURRENT.property_name_status(prop_name);
    if !matches!(status, zenui_style::cascade::CapabilityStatus::Supported) {
        return Err(syn::Error::new_spanned(
            &attribute.key,
            format!("unsupported style property `style:{prop_name}`: {status:?}"),
        ));
    }
    if let Some(literal) = literal_string(attribute) {
        if literal.trim().is_empty() {
            return Ok(LoweredCssStyle::StaticBlob(None));
        }
        let parsed = zenui_style::cascade::InlineDecl::parse_single_property(
            prop_name,
            &literal,
            zenui_style::cascade::CapabilityMatrix::CURRENT,
        )
        .map_err(|err| {
            syn::Error::new_spanned(
                attribute,
                format!("invalid CSS value for `style:{prop_name}`: {err}"),
            )
        })?;
        return Ok(LoweredCssStyle::StaticBlob(Some(
            inline_style::emit_inline_decls_blob(&parsed, root, attribute.span()),
        )));
    }
    let expr = unbraced(expression(attribute)?);
    if let Some(kind) = literal_kind(expr) {
        return Err(syn::Error::new_spanned(
            expr,
            format!(
                "style:{prop_name} expects a CSS string literal or a typed value/read expression, not {kind}"
            ),
        ));
    }
    let value = data_position(expr, root)?;
    Ok(LoweredCssStyle::DynamicExpr(
        quote_spanned! {expr.span()=> #value },
    ))
}

/// 识别字面量（含一元负号、括号与宏分组），返回面向用户的字面量种类。
pub(crate) fn literal_kind(expression: &Expr) -> Option<&'static str> {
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
pub(crate) fn unbraced(expression: &Expr) -> &Expr {
    if let Expr::Block(block) = expression
        && block.attrs.is_empty()
        && block.label.is_none()
        && let [syn::Stmt::Expr(inner, None)] = block.block.stmts.as_slice()
    {
        inner
    } else {
        expression
    }
}

/// 数据位置的闭包字面量在挂载时按位置表降为隐式 `memo`。
///
/// 只认字面闭包本身；带语句或多语句的块保持原表达式，交给类型检查。
/// 闭包按 `move` 捕获：`memo` 要求 `'static`，而句柄（Signal/Memo/Field）
/// 是 `Copy`，移动捕获后仍可在其他位置使用。
pub(crate) fn data_position(expression: &Expr, root: &syn::Path) -> syn::Result<TokenStream> {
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
pub(crate) fn closure_literal(expression: &Expr) -> Option<&syn::ExprClosure> {
    match unbraced(expression) {
        Expr::Closure(closure) => Some(closure),
        _ => None,
    }
}

/// `{true}` 与裸 `true` 都是布尔字面量；其他表达式返回 `None`。
pub(crate) fn bool_literal(expression: &Expr) -> Option<syn::LitBool> {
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
    let mut part_ctx: Option<TokenStream> = None;
    let mut class = ClassLowering::default();
    let mut override_ops: Vec<TokenStream> = Vec::new();
    let mut ref_seen = false;
    let mut raw_style_seen = false;
    let mut style_names: Vec<String> = Vec::new();
    let mut event_names: Vec<String> = Vec::new();
    for raw_attribute in element.attributes() {
        let NodeAttribute::Attribute(attribute) = raw_attribute else {
            return Err(syn::Error::new_spanned(
                raw_attribute,
                "view! does not implement spread attributes",
            ));
        };
        let key_text = attribute.key.to_string();
        if key_text == "ref" {
            if ref_seen {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    "duplicate ref attribute",
                ));
            }
            ref_seen = true;
            let expr = expression(attribute)?;
            if let Some(kind) = literal_kind(unbraced(expr)) {
                return Err(syn::Error::new_spanned(
                    unbraced(expr),
                    format!("ref expects an ElementRef created in component setup, not {kind}"),
                ));
            }
            let inner = unbraced(expr);
            override_ops.push(quote_spanned! {expr.span()=> .bind(#inner) });
            continue;
        }
        if key_text == "part" {
            if part_ctx.is_some() {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    "duplicate part attribute",
                ));
            }
            let expr = expression(attribute)?;
            let inner = unbraced(expr);
            part_ctx = Some(quote_spanned! {expr.span()=> #inner });
            continue;
        }
        if key_text == "class" {
            if class_seen {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    "duplicate class attribute",
                ));
            }
            class_seen = true;
            // 组件的 `class` 经编译期降级为 `&'static Sheet` 或动态 `ClassInput`，
            // 直接交给组件自身的 `.class(...)` prop 决定落点，不再经 `scoped()` 复制到每个根节点。
            class = lower_class(attribute, root, scope.is_some())?;
            if let Some(sheet) = &class.compiled_sheet {
                setters.push(quote_spanned! {class.span=> .class(#sheet) });
            } else if let Some(expr) = &class.dynamic_expr {
                let inner_expr = expr;
                setters.push(quote_spanned! {class.span=> .class(#inner_expr) });
            } else {
                setters.push(quote_spanned! {class.span=> .class(#root::view::ClassInput::Empty) });
            }
            continue;
        }
        if key_text == "style" {
            if raw_style_seen {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    "duplicate style attribute",
                ));
            }
            raw_style_seen = true;
            let inline_expr = inline_style::lower_raw_style(attribute, root)?;
            override_ops.push(quote_spanned! {attribute.span()=>
                .inline_decls_result(#inline_expr)
            });
            continue;
        }
        if let Some(prop_name) = key_text.strip_prefix("style:") {
            if style_names.contains(&key_text) {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    format!("duplicate style attribute `{key_text}`"),
                ));
            }
            style_names.push(key_text.clone());
            match lower_general_css_style(prop_name, attribute, root)? {
                LoweredCssStyle::StaticBlob(Some((inline_expr, _))) => {
                    override_ops.push(quote_spanned! {attribute.span()=>
                        .inline_decls_result(#inline_expr)
                    });
                }
                LoweredCssStyle::StaticBlob(None) => {}
                LoweredCssStyle::DynamicExpr(val) => {
                    override_ops.push(quote_spanned! {attribute.span()=>
                        .css_style(#prop_name, #val)
                    });
                }
            }
            continue;
        }
        // 与 Rust prop 标识符语法完全正交的元素级属性（`aria:*`、`data:*`、`on:*`、
        // `tab-index`、`access-key` 及连字符关系键）直接作为调用点覆写透传到组件根元素，
        // 无需在每个组件上重复声明转发 props。
        if key_text.starts_with("aria:")
            || key_text.starts_with("data:")
            || key_text.starts_with("on:")
            || matches!(
                key_text.as_str(),
                "tab-index"
                    | "access-key"
                    | "labelled-by"
                    | "described-by"
                    | "error-message"
                    | "active-descendant"
            )
        {
            if key_text.starts_with("on:") {
                if event_names.contains(&key_text) {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        format!("duplicate event handler `{key_text}`"),
                    ));
                }
                event_names.push(key_text.clone());
            }
            let attr_expr = lower_attribute(raw_attribute, root)?;
            override_ops.push(quote_spanned! {attribute.span()=> .attr(#attr_expr) });
            continue;
        }
        let key = syn::parse_str::<syn::Ident>(&key_text).map_err(|_| {
            syn::Error::new_spanned(
                &attribute.key,
                format!("`{key_text}` is not a valid Rust prop identifier on component `{tag}`"),
            )
        })?;
        if matches!(attribute.possible_value, KeyedAttributeValue::None) {
            setters.push(quote_spanned! {attribute.span()=> .#key(true) });
        } else if let Some(string) = literal_string(attribute) {
            setters.push(quote! { .#key(#string) });
        } else {
            let expression = expression(attribute)?;
            let inner = unbraced(expression);
            setters.push(quote_spanned! {expression.span()=> .#key(#inner) });
        }
    }
    let component = syn::parse_str::<syn::Path>(tag).map_err(|_| {
        syn::Error::new_spanned(
            &element.open_tag.name,
            format!("`{tag}` is not a valid Rust component path"),
        )
    })?;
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
    // 仅把 `css!` 作用域表与 hook 断言套到组件节点上；调用方 `class` 已直接通过 `.class(...)`
    // 传给组件本身，避免 `scoped()` 重复下沉到组件全部根节点。
    let hook_only_class = ClassLowering {
        hooks: class.hooks,
        span: class.span,
        ..ClassLowering::default()
    };
    let node = scoped(&node, root, scope, &hook_only_class);
    let node = if let Some(part) = part_ctx {
        quote! { #root::view::PartContext::apply_to(#part, #node)? }
    } else {
        node
    };
    let node = if !override_ops.is_empty() {
        quote! {
            #root::view::PartContext::apply_overrides_to(
                #root::view::PartContext::new() #(#override_ops)*,
                #node,
            )?
        }
    } else {
        node
    };
    Ok(node)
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
    #[cfg(test)]
    tests::clear_recorded_ir();
    let ComponentOptions { root } = syn::parse2(attribute)?;
    let mut function: ItemFn = syn::parse2(item)?;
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
    let generics = &function.sig.generics;
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let has_generics = !generics.params.is_empty();
    let phantom_type_params: Vec<TokenStream> = generics
        .params
        .iter()
        .filter_map(|p| match p {
            syn::GenericParam::Type(tp) => {
                let id = &tp.ident;
                Some(quote! { #id })
            }
            syn::GenericParam::Lifetime(lt) => {
                let l = &lt.lifetime;
                Some(quote! { &#l () })
            }
            syn::GenericParam::Const(_) => None,
        })
        .collect();
    let phantom_field = if phantom_type_params.is_empty() {
        quote! {}
    } else {
        quote! { __zenui_marker: ::core::marker::PhantomData<fn() -> (#(#phantom_type_params,)*)>, }
    };
    let phantom_init = if phantom_type_params.is_empty() {
        quote! {}
    } else {
        quote! { __zenui_marker: ::core::marker::PhantomData, }
    };

    // 保留文档与常见外层属性（`#[doc]`、`#[cfg]`、`#[allow]`、`#[deprecated]`）。
    let preserved_attrs: Vec<&syn::Attribute> = function
        .attrs
        .iter()
        .filter(|attr| {
            attr.path().is_ident("doc")
                || attr.path().is_ident("cfg")
                || attr.path().is_ident("allow")
                || attr.path().is_ident("deprecated")
        })
        .collect();
    let cfg_and_allow_attrs: Vec<&syn::Attribute> = function
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("allow"))
        .collect();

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
        if let Some(inner_ty) = option_inner_type(&field_type) {
            setters.push(quote! {
                pub fn #field<__ZenuiOptMarker>(
                    mut self,
                    value: impl #root::view::IntoOptionProp<#inner_ty, __ZenuiOptMarker>,
                ) -> Self {
                    self.#field = ::core::option::Option::Some(value.into_option_prop());
                    self
                }
            });
        } else {
            setters.push(quote! {
                #[inline]
                pub fn #field(mut self, value: impl ::core::convert::Into<#field_type>) -> Self {
                    self.#field = ::core::option::Option::Some(value.into());
                    self
                }
            });
        }
        let pat = &argument.pat;
        let ty = &argument.ty;
        parameters.push(quote! { #pat: #ty });
        arguments.push(match optional {
            OptionalKind::Required => quote! {
                self.#field.ok_or_else(|| #root::MountError::missing_prop(stringify!(#field)))?
            },
            OptionalKind::Default => quote! { self.#field.unwrap_or_default() },
            OptionalKind::DefaultExpr(expr) => quote! { self.#field.unwrap_or_else(|| #expr) },
        });
    }

    // 函数体里的 `css!` 语句在展开期合成组件的作用域表并从函数体移除；
    // 有 `css!` 或显式 `root = ...` 时内部 `view!`/`recipe!` 自动继承。
    let propagate_root = root != default_root();
    let scope = scope::rewrite_component_body(&mut function.block, &root, propagate_root)?;
    let body = &function.block;
    let struct_def = if has_generics {
        quote! {
            #(#preserved_attrs)*
            #visibility struct #name #generics (
                ::core::marker::PhantomData<fn() -> (#(#phantom_type_params,)*)>
            ) #where_clause;
        }
    } else {
        quote! {
            #(#preserved_attrs)*
            #visibility struct #name;
        }
    };
    let render_call = if has_generics {
        let turbofish = ty_generics.as_turbofish();
        quote! { #render_name #turbofish (#(#arguments),*) }
    } else {
        quote! { #render_name(#(#arguments),*) }
    };
    Ok(quote! {
        #struct_def

        // 生成的 builder 是组件宏的固定 API 面；作者写的文档落在组件结构上。
        #(#cfg_and_allow_attrs)*
        #[allow(missing_docs)]
        #[allow(non_camel_case_types)]
        #visibility struct #builder_name #generics #where_clause {
            #(#fields,)*
            #phantom_field
        }

        #(#cfg_and_allow_attrs)*
        #[allow(missing_docs)]
        impl #impl_generics #name #ty_generics #where_clause {
            #[inline]
            pub fn builder() -> #builder_name #ty_generics {
                #builder_name {
                    #(#defaults,)*
                    #phantom_init
                }
            }
        }

        #(#cfg_and_allow_attrs)*
        #[allow(missing_docs)]
        impl #impl_generics #builder_name #ty_generics #where_clause {
            #(#setters)*

            #[inline]
            pub fn mount(self) -> #root::MountResult<#root::MountPlan> {
                #render_call
            }
        }

        #(#cfg_and_allow_attrs)*
        #[allow(non_snake_case)]
        fn #render_name #generics (#(#parameters),*) -> #root::MountResult<#root::MountPlan> #where_clause {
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

fn option_inner_type(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let last = path.path.segments.last()?;
    if last.ident != "Option" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    if args.args.len() != 1 {
        return None;
    }
    match &args.args[0] {
        syn::GenericArgument::Type(inner) => Some(inner),
        _ => None,
    }
}

enum OptionalKind {
    Required,
    Default,
    DefaultExpr(Box<Expr>),
}

/// 参数是否标注 `#[optional]` 或 `#[optional(default_expr)]`；其它参数属性一律拒绝。
fn optional_param(argument: &syn::PatType) -> syn::Result<OptionalKind> {
    let mut kind = OptionalKind::Required;
    for attribute in &argument.attrs {
        if attribute.path().is_ident("optional") {
            match &attribute.meta {
                syn::Meta::Path(_) => kind = OptionalKind::Default,
                syn::Meta::List(list) => {
                    let expr: Expr = syn::parse2(list.tokens.clone()).map_err(|err| {
                        syn::Error::new(
                            err.span(),
                            "`#[optional(...)]` expects a default value expression",
                        )
                    })?;
                    kind = OptionalKind::DefaultExpr(Box::new(expr));
                }
                syn::Meta::NameValue(_) => {
                    return Err(syn::Error::new_spanned(
                        attribute,
                        "use `#[optional]` or `#[optional(default_expr)]`",
                    ));
                }
            }
        } else {
            return Err(syn::Error::new_spanned(
                attribute,
                "#[component] parameters accept only the `optional` attribute",
            ));
        }
    }
    Ok(kind)
}

#[cfg(test)]
mod tests;
