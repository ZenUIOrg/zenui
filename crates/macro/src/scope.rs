//! `css!` 作用域表：`#[component]` 的函数体重写与 `view!` 的作用域传播。
//!
//! 函数式过程宏只看到自己的 token，无法影响后面的 `view!`；作用域由
//! `#[component]` 重写函数体实现：收集函数体里的 `css!` 语句，用
//! `zenui-css` 的扫描器校验块结构并取出选择器声明的 class hook，合成一个
//! 组件级的 `static` 作用域表，再给函数体语句与表达式里的每个 `view!` 注入
//! `scope = <表>;` 前缀。`view!` 为非工具类 token 生成的 const 断言读的正是
//! 这张表。嵌套 item（`fn`、`impl`、`const`、`static`、`mod` …）自带作用域，
//! 里面的 `view!` 不注入；语法树与 token 流里都是这样，token 流里的 item
//! 交给 syn 的 item 解析器识别。注入是文本级的：item 位置的宏调用在 token 层
//! 看不出它展开成什么，它捕获的 token 里的 `view!` 照样拿到这张表；属性的 token
//! 树同样只看 token。校验与注入分开：函数体里每个宏调用与每条属性的 token 树都
//! 扫一遍，藏在任何深度的 `css!` 都报错；语法树上的嵌套 item 不扫，它自带作用域，
//! token 树里的 item 不跳过——token 层看不出它展开成函数体的语句还是自带作用域的
//! item。名字比较不看原始标识符的写法：`r#css!` 与 `css!`、`r#view!` 与 `view!`
//! 各是同一个宏。带属性的外层报属性诊断，token 树里 `#[…]` 之后的第一个括号组也算。

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream, Parser};
use syn::visit_mut::{self, VisitMut};
use syn::{Attribute, Block, Expr, Stmt, spanned::Spanned};

/// 作用域表 `static` 的名字；`#[component]` 声明它，`view!` 的展开引用它。
pub(crate) const SCOPE_CONST: &str = "__ZENUI_SCOPE";

/// 标识符拼成的名字是否是给定的名字；`r#css` 与 `css`、`r#root` 与 `root` 是同一个名字。
pub(crate) fn is_ident(ident: &proc_macro2::Ident, name: &str) -> bool {
    let text = ident.to_string();
    text.strip_prefix("r#").unwrap_or(&text) == name
}

/// 宏路径的最后一段是否是给定的名字。
pub(crate) fn is_macro(mac: &syn::Macro, name: &str) -> bool {
    mac.path
        .segments
        .last()
        .is_some_and(|segment| is_ident(&segment.ident, name))
}

/// 收集函数体里的 `css!` 语句并把它们移除。
pub(crate) struct ScopeCollector {
    blocks: Vec<syn::Macro>,
    errors: Vec<syn::Error>,
    /// 包围当前节点、自身带属性的语句与表达式；`css!` 在它们内部同样被
    /// 拒绝，因为属性宏先于 `cfg` 生效。
    attributed: Vec<Attribute>,
}

impl ScopeCollector {
    /// 空收集器。
    pub(crate) fn new() -> Self {
        Self {
            blocks: Vec::new(),
            errors: Vec::new(),
            attributed: Vec::new(),
        }
    }

    /// 收集到的 `css!` 块；收集期间遇到表达式位置的 `css!` 时返回合并后的
    /// 错误。
    pub(crate) fn finish(self) -> syn::Result<Vec<syn::Macro>> {
        match combine(self.errors) {
            Some(error) => Err(error),
            None => Ok(self.blocks),
        }
    }
}

impl VisitMut for ScopeCollector {
    fn visit_item_mut(&mut self, _item: &mut syn::Item) {
        // 嵌套 item 自带作用域：它自己的 `#[component]`（如果有）负责重写，
        // 外层的 `css!` 与作用域表都不属于它。
    }

    fn visit_stmt_mut(&mut self, stmt: &mut Stmt) {
        let depth = self.attributed.len();
        match stmt {
            Stmt::Macro(stmt_macro) if is_macro(&stmt_macro.mac, "css") => {
                // 属性宏先于 `cfg` 生效：语句被移除，属性永远不会被应用。带
                // `#[cfg]` 的块照样声明 hook、照样在展开期校验，所以拒绝；
                // 语句被带属性的语句或表达式包住时也一样。
                if let Some(attribute) = stmt_macro.attrs.first().or(self.attributed.last()) {
                    self.errors.push(attribute_error(attribute));
                    return;
                }
                self.blocks.push(stmt_macro.mac.clone());
                *stmt = Stmt::Expr(Expr::Verbatim(TokenStream::new()), None);
                return;
            }
            Stmt::Macro(stmt_macro) => push_attribute(&mut self.attributed, &stmt_macro.attrs),
            Stmt::Local(local) => push_attribute(&mut self.attributed, &local.attrs),
            // item 的属性由 item 自己应用：嵌套 item 不被重写。
            Stmt::Item(_) | Stmt::Expr(_, _) => {}
        }
        visit_mut::visit_stmt_mut(self, stmt);
        self.attributed.truncate(depth);
    }

    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        let depth = self.attributed.len();
        push_attribute(&mut self.attributed, expr_attrs(expr));
        visit_mut::visit_expr_mut(self, expr);
        self.attributed.truncate(depth);
    }

    fn visit_arm_mut(&mut self, arm: &mut syn::Arm) {
        let depth = self.attributed.len();
        push_attribute(&mut self.attributed, &arm.attrs);
        visit_mut::visit_arm_mut(self, arm);
        self.attributed.truncate(depth);
    }

    fn visit_expr_macro_mut(&mut self, expr: &mut syn::ExprMacro) {
        if is_macro(&expr.mac, "css") {
            self.errors
                .push(match expr.attrs.first().or(self.attributed.last()) {
                    Some(attribute) => attribute_error(attribute),
                    None => syn::Error::new_spanned(
                        &expr.mac,
                        "`css!` must be a statement in a `#[component]` function",
                    ),
                });
            return;
        }
        visit_mut::visit_expr_macro_mut(self, expr);
    }
}

/// 记下包围当前节点的那条属性。
fn push_attribute(stack: &mut Vec<Attribute>, attrs: &[Attribute]) {
    if let Some(attribute) = attrs.first() {
        stack.push(attribute.clone());
    }
}

/// 函数体里每个宏调用与每条属性的 token 树都扫一遍，找出藏在里面的 `css!`。
///
/// 校验与注入是两件事：注入按 item 边界跳过，校验不看边界。`view!` 模板、其它
/// 宏的 token 树、token 树里的 item、以及属性自己的 token 树里出现的 `css !` 都不是
/// 函数体的语句，作用域表收集不到，一律报错。语法树上的嵌套 item 不扫：它自带
/// 作用域，嵌套的 `#[component]` 各自收集自己的块。token 树里的 item 不跳过：token
/// 层看不出它展开成函数体的语句还是自带作用域的 item，由宏在函数体里拼出带 `css!`
/// 的嵌套 `#[component]` 因此也被拒绝。看不到的还有 `#[component]` 展开之后才由
/// 别的宏拼出来的 `css!` 语句；它展开时由 `css!` 自己报编译错误。`r#css!` 同样算
/// `css!`；带属性的外层报属性诊断，token 树里 `#[…]` 之后的第一个括号组（到 `;`
/// 为止）也算。
struct HiddenCssValidator {
    errors: Vec<syn::Error>,
    /// 包围当前节点、自身带属性的语句、表达式与 match 分支。
    attributed: Vec<Attribute>,
}

impl HiddenCssValidator {
    /// 空校验器。
    fn new() -> Self {
        Self {
            errors: Vec::new(),
            attributed: Vec::new(),
        }
    }

    /// 校验期间遇到的错误。
    fn finish(self) -> syn::Result<()> {
        match combine(self.errors) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl VisitMut for HiddenCssValidator {
    fn visit_item_mut(&mut self, _item: &mut syn::Item) {
        // 嵌套 item 不属于这个组件：它有没有 `#[component]`、里面的 `css!` 怎么
        // 算，由它自己的 `#[component]` 或 `css!` 自己的编译错误负责。
    }

    fn visit_stmt_mut(&mut self, stmt: &mut Stmt) {
        let depth = self.attributed.len();
        match stmt {
            Stmt::Macro(stmt_macro) => push_attribute(&mut self.attributed, &stmt_macro.attrs),
            Stmt::Local(local) => push_attribute(&mut self.attributed, &local.attrs),
            Stmt::Item(_) | Stmt::Expr(_, _) => {}
        }
        visit_mut::visit_stmt_mut(self, stmt);
        self.attributed.truncate(depth);
    }

    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        let depth = self.attributed.len();
        push_attribute(&mut self.attributed, expr_attrs(expr));
        visit_mut::visit_expr_mut(self, expr);
        self.attributed.truncate(depth);
    }

    fn visit_arm_mut(&mut self, arm: &mut syn::Arm) {
        let depth = self.attributed.len();
        push_attribute(&mut self.attributed, &arm.attrs);
        visit_mut::visit_arm_mut(self, arm);
        self.attributed.truncate(depth);
    }

    fn visit_macro_mut(&mut self, mac: &mut syn::Macro) {
        scan_hidden_css(&mac.tokens, self.attributed.last(), &mut self.errors);
    }

    fn visit_attribute_mut(&mut self, attribute: &mut Attribute) {
        // 属性宏拿到的是它后面的语句或表达式；属性自己的 token 树里藏着的 `css!`
        // 永远不是函数体的语句，位置诊断不借用包围它的属性。
        scan_hidden_css(&quote!(#attribute), None, &mut self.errors);
    }
}

/// token 流里任何深度的 `css !` 调用；`attributed` 是包围它的带属性祖先。
///
/// token 层看不到语句边界，属性只能按 token 读：`#` 加一个方括号组是一条
/// 属性，它作用于本层接下来的第一个括号组（宏调用的实参、块、参数列表……），
/// 到 `;` 为止；再往后的语句不带这条属性。属性自己的 token 树同样要扫，里面
/// 藏着的 `css!` 不是语句，报位置诊断。
fn scan_hidden_css(
    stream: &TokenStream,
    attributed: Option<&Attribute>,
    errors: &mut Vec<syn::Error>,
) {
    let trees: Vec<TokenTree> = stream.clone().into_iter().collect();
    let mut pending: Option<Attribute> = None;
    let mut index = 0;
    while index < trees.len() {
        if let TokenTree::Punct(pound) = &trees[index]
            && pound.as_char() == '#'
            && let Some(TokenTree::Group(attribute)) = trees.get(index + 1)
            && attribute.delimiter() == Delimiter::Bracket
        {
            // 属性自己的 token 树里藏着的 `css!` 不是语句；它后面那个括号组才归
            // 这条属性管。
            scan_hidden_css(&attribute.stream(), None, errors);
            let tokens: TokenStream = trees[index..index + 2].iter().cloned().collect();
            if let Some(attribute) = Attribute::parse_outer
                .parse2(tokens)
                .ok()
                .and_then(|mut parsed| parsed.pop())
            {
                pending.get_or_insert(attribute);
            }
            index += 2;
            continue;
        }
        if matches!(&trees[index], TokenTree::Punct(punct) if punct.as_char() == ';') {
            pending = None;
            index += 1;
            continue;
        }
        if let TokenTree::Ident(name) = &trees[index]
            && is_ident(name, "css")
            && matches!(trees.get(index + 1), Some(TokenTree::Punct(punct)) if punct.as_char() == '!')
            && matches!(trees.get(index + 2), Some(TokenTree::Group(_)))
        {
            errors.push(match pending.as_ref().or(attributed) {
                Some(attribute) => attribute_error(attribute),
                None => syn::Error::new(
                    name.span(),
                    "`css!` must be a statement in a `#[component]` function",
                ),
            });
            pending = None;
            index += 3;
            continue;
        }
        if let TokenTree::Group(group) = &trees[index] {
            scan_hidden_css(&group.stream(), pending.as_ref().or(attributed), errors);
            pending = None;
        }
        index += 1;
    }
}

/// `css!` 落在带属性的语句或表达式里时的诊断。
fn attribute_error(attribute: &Attribute) -> syn::Error {
    syn::Error::new_spanned(
        attribute,
        "`css!` does not accept attributes: `#[cfg(…)]` and other attributes on a `css!` \
         statement, or on a statement or expression around it, are not applied, because \
         `#[component]` removes the `css!` statement before `cfg` runs; put the condition on \
         the whole component, or keep the condition inside the block with `@media`, \
         `@container` or `@supports`",
    )
}

/// 表达式节点上的属性。
fn expr_attrs(expr: &Expr) -> &[Attribute] {
    match expr {
        Expr::Array(expr) => &expr.attrs,
        Expr::Assign(expr) => &expr.attrs,
        Expr::Async(expr) => &expr.attrs,
        Expr::Await(expr) => &expr.attrs,
        Expr::Binary(expr) => &expr.attrs,
        Expr::Block(expr) => &expr.attrs,
        Expr::Break(expr) => &expr.attrs,
        Expr::Call(expr) => &expr.attrs,
        Expr::Cast(expr) => &expr.attrs,
        Expr::Closure(expr) => &expr.attrs,
        Expr::Const(expr) => &expr.attrs,
        Expr::Continue(expr) => &expr.attrs,
        Expr::Field(expr) => &expr.attrs,
        Expr::ForLoop(expr) => &expr.attrs,
        Expr::Group(expr) => &expr.attrs,
        Expr::If(expr) => &expr.attrs,
        Expr::Index(expr) => &expr.attrs,
        Expr::Infer(expr) => &expr.attrs,
        Expr::Let(expr) => &expr.attrs,
        Expr::Lit(expr) => &expr.attrs,
        Expr::Loop(expr) => &expr.attrs,
        Expr::Macro(expr) => &expr.attrs,
        Expr::Match(expr) => &expr.attrs,
        Expr::MethodCall(expr) => &expr.attrs,
        Expr::Paren(expr) => &expr.attrs,
        Expr::Path(expr) => &expr.attrs,
        Expr::Range(expr) => &expr.attrs,
        Expr::RawAddr(expr) => &expr.attrs,
        Expr::Reference(expr) => &expr.attrs,
        Expr::Repeat(expr) => &expr.attrs,
        Expr::Return(expr) => &expr.attrs,
        Expr::Struct(expr) => &expr.attrs,
        Expr::Try(expr) => &expr.attrs,
        Expr::TryBlock(expr) => &expr.attrs,
        Expr::Tuple(expr) => &expr.attrs,
        Expr::Unary(expr) => &expr.attrs,
        Expr::Unsafe(expr) => &expr.attrs,
        Expr::Verbatim(_) => &[],
        Expr::While(expr) => &expr.attrs,
        Expr::Yield(expr) => &expr.attrs,
        // syn 的 `Expr` 标了 `non_exhaustive`：升级 syn 后要核对新变体是否带
        // 属性，带的话在这里补一行。
        _ => &[],
    }
}

/// 给函数体里每个宏调用的 token 套上作用域与可选 `root` 传播规则。
pub(crate) struct ScopeInjector<'a> {
    /// 组件的作用域表；组件没有 `css!` 时为 `None`，此时只校验 token 或传播 `root`。
    scope: Option<&'a syn::Path>,
    /// 非默认 `#[component(root = ...)]` 路径，自动注入给内部未显式写 `root = ...` 的 `view!`/`recipe!`。
    root_override: Option<&'a syn::Path>,
    errors: Vec<syn::Error>,
}

impl<'a> ScopeInjector<'a> {
    /// 注入器。
    pub(crate) fn new(scope: Option<&'a syn::Path>, root_override: Option<&'a syn::Path>) -> Self {
        Self {
            scope,
            root_override,
            errors: Vec::new(),
        }
    }

    /// 重写期间遇到的错误。
    pub(crate) fn finish(self) -> syn::Result<()> {
        match combine(self.errors) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl VisitMut for ScopeInjector<'_> {
    // 嵌套 item 里的 `view!` 不属于组件：它等同于写在组件之外的 `view!`。
    fn visit_item_mut(&mut self, _item: &mut syn::Item) {}

    fn visit_macro_mut(&mut self, mac: &mut syn::Macro) {
        let result = if is_macro(mac, "view") {
            rewrite_view(
                mac.tokens.clone(),
                self.scope,
                self.root_override,
                mac.path.span(),
            )
        } else if is_macro(mac, "recipe") {
            Ok(rewrite_recipe_root(mac.tokens.clone(), self.root_override))
        } else {
            rewrite_tokens(mac.tokens.clone(), self.scope, self.root_override)
        };
        match result {
            Ok(tokens) => mac.tokens = tokens,
            Err(error) => self.errors.push(error),
        }
    }

    fn visit_meta_list_mut(&mut self, meta: &mut syn::MetaList) {
        // 属性宏在 `#[component]` 之后才展开：它捕获的 token 里的 `view!` 同样按
        // 函数体里的 `view!` 处理。
        match rewrite_tokens(meta.tokens.clone(), self.scope, self.root_override) {
            Ok(tokens) => meta.tokens = tokens,
            Err(error) => self.errors.push(error),
        }
    }
}

/// 重写 `#[component]` 的函数体：移除 `css!` 语句并返回作用域表常量的声明，
/// 同时把显式 `root = ...` 传播到函数体内部未显式指定 `root` 的 `view!`/`recipe!`。
pub(crate) fn rewrite_component_body(
    block: &mut Block,
    root: &syn::Path,
    propagate_root: bool,
) -> syn::Result<TokenStream> {
    let mut collector = ScopeCollector::new();
    collector.visit_block_mut(block);
    let blocks = collector.finish()?;
    // 校验只读 token：在一份克隆上走，不改动函数体。
    let mut probe = block.clone();
    let mut validator = HiddenCssValidator::new();
    validator.visit_block_mut(&mut probe);
    validator.finish()?;
    let compiled = crate::css_block::compile_css_blocks(&blocks)?;
    let hooks = &compiled.hooks;
    let scope: syn::Path = syn::parse_str(SCOPE_CONST).expect("a plain identifier is a path");
    let root_override = propagate_root.then_some(root);
    let mut injector = ScopeInjector::new((!blocks.is_empty()).then_some(&scope), root_override);
    injector.visit_block_mut(block);
    injector.finish()?;
    if blocks.is_empty() {
        return Ok(TokenStream::new());
    }
    let name = format_ident!("{SCOPE_CONST}");
    let cache_name = format_ident!("{SCOPE_CONST}_CACHE");
    let static_name = format_ident!("{SCOPE_CONST}_STATIC");
    let ir_expr: TokenStream = compiled
        .static_sheet_expr
        .as_deref()
        .expect("non-empty css! blocks must emit StaticSheet IR")
        .parse()
        .expect("valid StaticSheet Rust tokens");
    let cap_assert = crate::inline_style::emit_target_caps_assert(
        root,
        compiled.required_caps,
        blocks[0].span(),
    );
    Ok(quote! {
        #cap_assert
        // 只有函数体里的 `view!` 引用这张表；表是组件级的 static：函数体里每个
        // `view!` 根引用的是同一张表。宏生成的 static 不触发 dead_code，
        // `pass/css_without_view.rs` 在 `#![deny(dead_code)]` 下钉住这一点。
        #[doc(hidden)]
        #[allow(dead_code)]
        static #cache_name: ::std::sync::OnceLock<#root::style::cascade::CompiledSheet> =
            ::std::sync::OnceLock::new();
        #[doc(hidden)]
        #[allow(dead_code)]
        const #static_name: #root::style::cascade::static_ir::StaticSheet = {
            use #root::style::cascade::static_ir as __z;
            #ir_expr
        };
        #[doc(hidden)]
        static #name: #root::style::cascade::Sheet =
            #root::style::cascade::Sheet::scope_static_sheet(
                &[#(#hooks),*],
                &#static_name,
                &#cache_name,
            );
    })
}

/// 给 token 流里的宏调用套上作用域与可选 `root` 规则。
pub(crate) fn rewrite_tokens(
    stream: TokenStream,
    scope: Option<&syn::Path>,
    root_override: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut output = Vec::with_capacity(trees.len());
    let mut index = 0;
    while index < trees.len() {
        if let Some(len) = item_len(&trees, index) {
            output.extend(trees[index..index + len].iter().cloned());
            index += len;
            continue;
        }
        let invoked = matches!(trees.get(index + 1), Some(TokenTree::Punct(punct)) if punct.as_char() == '!')
            && matches!(trees.get(index + 2), Some(TokenTree::Group(_)));
        let name = match &trees[index] {
            TokenTree::Ident(name) if invoked => Some(name.to_string()),
            _ => None,
        };
        match name
            .as_deref()
            .map(|name| name.strip_prefix("r#").unwrap_or(name))
        {
            Some("view") => {
                let Some(TokenTree::Group(group)) = trees.get(index + 2) else {
                    unreachable!("a macro invocation ends in a group");
                };
                let inner =
                    rewrite_view(group.stream(), scope, root_override, trees[index].span())?;
                output.push(trees[index].clone());
                output.push(trees[index + 1].clone());
                output.push(TokenTree::Group(regroup(group, inner)));
                index += 3;
            }
            Some("recipe") => {
                let Some(TokenTree::Group(group)) = trees.get(index + 2) else {
                    unreachable!("a macro invocation ends in a group");
                };
                let inner = rewrite_recipe_root(group.stream(), root_override);
                output.push(trees[index].clone());
                output.push(trees[index + 1].clone());
                output.push(TokenTree::Group(regroup(group, inner)));
                index += 3;
            }
            _ => {
                match &trees[index] {
                    TokenTree::Group(group) => {
                        let inner = rewrite_tokens(group.stream(), scope, root_override)?;
                        output.push(TokenTree::Group(regroup(group, inner)));
                    }
                    other => output.push(other.clone()),
                }
                index += 1;
            }
        }
    }
    Ok(output.into_iter().collect())
}

/// 用新的内容重建一个括号组，span 与分隔符沿用原来的。
fn regroup(group: &Group, stream: TokenStream) -> Group {
    let mut rebuilt = Group::new(group.delimiter(), stream);
    rebuilt.set_span(group.span());
    rebuilt
}

/// item 的起始关键字；只有这些 token 才尝试按 item 解析。
///
/// `unsafe` 与 `async` 在这里是因为 `unsafe impl`、`async fn` 这类 item 以它们
/// 开头；`unsafe { … }`、`async { … }` 这样的块表达式解析不成 item。
const ITEM_KEYWORDS: &[&str] = &[
    "async",
    "auto",
    "const",
    "default",
    "enum",
    "extern",
    "fn",
    "impl",
    "macro_rules",
    "mod",
    "pub",
    "static",
    "struct",
    "trait",
    "type",
    "union",
    "unsafe",
    "use",
];

/// `trees[index..]` 的开头是否是一个 item；是则返回它占用的 token 树个数。
///
/// 判定交给 syn 的 item 解析器：`const { … }`、`unsafe { … }`、`async { … }`
/// 这类块表达式与 `fn(…) -> T`、`impl Trait` 这类类型写法解析不成 item，按
/// 普通 token 处理。
fn item_len(trees: &[TokenTree], index: usize) -> Option<usize> {
    let TokenTree::Ident(ident) = &trees[index] else {
        return None;
    };
    if !ITEM_KEYWORDS.contains(&ident.to_string().as_str()) {
        return None;
    }
    let rest: TokenStream = trees[index..].iter().cloned().collect();
    let parsed = syn::parse2::<ItemAndRest>(rest).ok()?;
    let consumed = trees.len() - index - parsed.rest.into_iter().count();
    (consumed > 0).then_some(consumed)
}

/// 一个 item 加上它之后的全部 token；后者用来数出 item 占用的 token 树个数。
struct ItemAndRest {
    rest: TokenStream,
}

impl Parse for ItemAndRest {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let _: syn::Item = input.parse()?;
        Ok(Self {
            rest: input.parse()?,
        })
    }
}

/// 给一次 `view!` 调用的模板按需补上 `scope = <表>;` 与 `root = <路径>;` 前缀。
fn rewrite_view(
    template: TokenStream,
    scope: Option<&syn::Path>,
    root_override: Option<&syn::Path>,
    span: proc_macro2::Span,
) -> syn::Result<TokenStream> {
    let mut out = template;
    if let Some(scope) = scope {
        if has_prefix(&out, "scope") {
            return Err(syn::Error::new(
                span,
                "a `view!` with an enclosing scope takes it from there: a component's `view!` gets \
                 the component's `css!` scope and a nested `view!` inherits the enclosing one; \
                 remove the `scope = …` prefix",
            ));
        }
        out = quote! { scope = #scope; #out };
    }
    if let Some(root) = root_override
        && !has_prefix(&out, "root")
    {
        out = quote! { root = #root; #out };
    }
    Ok(out)
}

fn rewrite_recipe_root(template: TokenStream, root_override: Option<&syn::Path>) -> TokenStream {
    if let Some(root) = root_override
        && !has_prefix(&template, "root")
    {
        quote! { root = #root; #template }
    } else {
        template
    }
}

/// 模板 token 流里嵌套的宏调用套上外层作用域与 `root`；两者均无时原样返回。
///
/// 带作用域的模板先扫一遍藏在任何深度的 `css!`，再注入作用域。
pub(crate) fn inject_into_tokens(
    stream: TokenStream,
    scope: Option<&syn::Path>,
    root_override: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    if scope.is_none() && root_override.is_none() {
        return Ok(stream);
    }
    if scope.is_some() {
        let mut errors = Vec::new();
        scan_hidden_css(&stream, None, &mut errors);
        if let Some(error) = combine(errors) {
            return Err(error);
        }
    }
    rewrite_tokens(stream, scope, root_override)
}

/// 检查 token 流头部前缀序列（`key = <path>; ...`）是否包含给定键（`root` 或 `scope`）。
fn has_prefix(tokens: &TokenStream, key: &str) -> bool {
    let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
    let mut i = 0;
    while i + 1 < trees.len() {
        let TokenTree::Ident(name) = &trees[i] else {
            break;
        };
        let is_prefix_key = is_ident(name, "root") || is_ident(name, "scope");
        if !is_prefix_key || !matches!(&trees[i + 1], TokenTree::Punct(p) if p.as_char() == '=') {
            break;
        }
        if is_ident(name, key) {
            return true;
        }
        // 跳过到当前前缀结尾 `;`
        i += 2;
        while i < trees.len() {
            if matches!(&trees[i], TokenTree::Punct(p) if p.as_char() == ';') {
                i += 1;
                break;
            }
            i += 1;
        }
    }
    false
}

fn combine(errors: Vec<syn::Error>) -> Option<syn::Error> {
    let mut errors = errors.into_iter();
    let mut combined = errors.next()?;
    for error in errors {
        combined.combine(error);
    }
    Some(combined)
}
