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

use proc_macro2::{Delimiter, Group, Spacing, TokenStream, TokenTree};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream, Parser};
use syn::visit_mut::{self, VisitMut};
use syn::{Attribute, Block, Expr, Stmt, spanned::Spanned};
use zenui_css::syntax::{
    Delimiter as CssDelimiter, Spacing as CssSpacing, SyntaxError, Token as CssToken,
};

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

/// 给函数体里每个宏调用的 token 套上作用域规则。
pub(crate) struct ScopeInjector<'a> {
    /// 组件的作用域表；组件没有 `css!` 时为 `None`，此时只校验 token。
    scope: Option<&'a syn::Path>,
    errors: Vec<syn::Error>,
}

impl<'a> ScopeInjector<'a> {
    /// 注入器。
    pub(crate) fn new(scope: Option<&'a syn::Path>) -> Self {
        Self {
            scope,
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
            match self.scope {
                Some(scope) => rewrite_view(mac.tokens.clone(), scope, mac.path.span()),
                None => Ok(mac.tokens.clone()),
            }
        } else {
            rewrite_tokens(mac.tokens.clone(), self.scope)
        };
        match result {
            Ok(tokens) => mac.tokens = tokens,
            Err(error) => self.errors.push(error),
        }
    }

    fn visit_meta_list_mut(&mut self, meta: &mut syn::MetaList) {
        // 属性宏在 `#[component]` 之后才展开：它捕获的 token 里的 `view!` 同样按
        // 函数体里的 `view!` 处理。
        match rewrite_tokens(meta.tokens.clone(), self.scope) {
            Ok(tokens) => meta.tokens = tokens,
            Err(error) => self.errors.push(error),
        }
    }
}

/// 重写 `#[component]` 的函数体：移除 `css!` 语句并返回作用域表常量的声明。
///
/// 函数体里没有 `css!` 时返回空 token，函数体保持原样；藏在其它宏 token 树里
/// 的 `css!` 照样被校验。
pub(crate) fn rewrite_component_body(
    block: &mut Block,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let mut collector = ScopeCollector::new();
    collector.visit_block_mut(block);
    let blocks = collector.finish()?;
    // 校验只读 token：在一份克隆上走，不改动函数体。
    let mut probe = block.clone();
    let mut validator = HiddenCssValidator::new();
    validator.visit_block_mut(&mut probe);
    validator.finish()?;
    let hooks = hooks_of(&blocks)?;
    let scope: syn::Path = syn::parse_str(SCOPE_CONST).expect("a plain identifier is a path");
    let mut injector = ScopeInjector::new((!blocks.is_empty()).then_some(&scope));
    injector.visit_block_mut(block);
    injector.finish()?;
    if blocks.is_empty() {
        return Ok(TokenStream::new());
    }
    let name = format_ident!("{SCOPE_CONST}");
    Ok(quote! {
        // 只有函数体里的 `view!` 引用这张表；表是组件级的 static：函数体里每个
        // `view!` 根引用的是同一张表。宏生成的 static 不触发 dead_code，
        // `pass/css_without_view.rs` 在 `#![deny(dead_code)]` 下钉住这一点。
        #[doc(hidden)]
        static #name: #root::style::cascade::Sheet =
            #root::style::cascade::Sheet::scope(&[#(#hooks),*]);
    })
}

/// 给 token 流里的宏调用套上作用域规则。
///
/// 语法树看不到宏的 token 内部，模板里嵌套的 `view!` 与其它宏 token 里的
/// `view!` 只能在 token 层识别：`名字` `!` 加一个括号组。藏在 token 里的
/// `css!` 由 [`scan_hidden_css`] 单独校验，这里不重复报告。
///
/// - item（`fn`、`impl`、`const`、`static`、`mod`、`macro_rules!` …）整段原样
///   跳过：它自带作用域，等同于写在组件之外。
/// - `view ! { … }` 补上 `scope = <表>;` 前缀；已经自带前缀时报错。补完不再
///   往里递归，那一层由这次 `view!` 展开时自己处理。没有作用域表时不补。
/// - 其它括号组继续递归。重建的括号组保留原来的 span，组内的编译错误仍然指向
///   源码里的位置。
pub(crate) fn rewrite_tokens(
    stream: TokenStream,
    scope: Option<&syn::Path>,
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
                let inner = match scope {
                    Some(scope) => rewrite_view(group.stream(), scope, trees[index].span())?,
                    None => group.stream(),
                };
                output.push(trees[index].clone());
                output.push(trees[index + 1].clone());
                output.push(TokenTree::Group(regroup(group, inner)));
                index += 3;
            }
            _ => {
                match &trees[index] {
                    TokenTree::Group(group) => {
                        let inner = rewrite_tokens(group.stream(), scope)?;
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

/// 给一次 `view!` 调用的模板补上 `scope = <表>;` 前缀。
///
/// 已经有前缀说明调用方想自己指定作用域，而外层已经有作用域，两者冲突。
/// 补完不再往模板里递归：模板内部嵌套的宏由这次 `view!` 展开时自己处理。
fn rewrite_view(
    template: TokenStream,
    scope: &syn::Path,
    span: proc_macro2::Span,
) -> syn::Result<TokenStream> {
    if starts_with_scope(&template) {
        return Err(syn::Error::new(
            span,
            "a `view!` with an enclosing scope takes it from there: a component's `view!` gets \
             the component's `css!` scope and a nested `view!` inherits the enclosing one; \
             remove the `scope = …` prefix",
        ));
    }
    Ok(quote! { scope = #scope; #template })
}

/// 模板 token 流里嵌套的宏调用套上外层作用域；没有作用域时原样返回。
///
/// 带作用域的模板先扫一遍藏在任何深度的 `css!`，再注入作用域。
pub(crate) fn inject_into_tokens(
    stream: TokenStream,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    let Some(scope) = scope else {
        return Ok(stream);
    };
    let mut errors = Vec::new();
    scan_hidden_css(&stream, None, &mut errors);
    if let Some(error) = combine(errors) {
        return Err(error);
    }
    rewrite_tokens(stream, Some(scope))
}

/// 全部 `css!` 块声明的 class hook，按首次出现的顺序去重。
fn hooks_of(blocks: &[syn::Macro]) -> syn::Result<Vec<String>> {
    let mut hooks: Vec<String> = Vec::new();
    for block in blocks {
        let tokens = syntax_tokens(block.tokens.clone())?;
        let found =
            zenui_css::syntax::scan(&tokens).map_err(|error| syntax_error(block, &error))?;
        for name in found {
            if !hooks.contains(&name) {
                hooks.push(name);
            }
        }
    }
    Ok(hooks)
}

/// 把过程宏的 token 流一对一地转成 `zenui-css` 的词法单元；下标因此可以在
/// 两个表示之间互查，扫描器报错时用它定位到出错的源码 token。
fn syntax_tokens(stream: TokenStream) -> syn::Result<Vec<CssToken>> {
    let mut tokens = Vec::new();
    for tree in stream {
        tokens.push(match tree {
            TokenTree::Ident(ident) => CssToken::Ident(ident.to_string()),
            TokenTree::Punct(punct) => CssToken::Punct {
                ch: punct.as_char(),
                spacing: match punct.spacing() {
                    Spacing::Joint => CssSpacing::Joint,
                    Spacing::Alone => CssSpacing::Alone,
                },
            },
            TokenTree::Literal(literal) => CssToken::Literal(literal.to_string()),
            TokenTree::Group(group) => CssToken::Group {
                delimiter: match group.delimiter() {
                    Delimiter::Parenthesis => CssDelimiter::Parenthesis,
                    Delimiter::Bracket => CssDelimiter::Bracket,
                    Delimiter::Brace => CssDelimiter::Brace,
                    Delimiter::None => {
                        return Err(syn::Error::new(
                            group.span(),
                            "`css!` does not accept interpolated token groups",
                        ));
                    }
                },
                tokens: syntax_tokens(group.stream())?,
            },
        });
    }
    Ok(tokens)
}

/// 把扫描器的 token 路径映射回源码 token 的 span。
fn syntax_error(block: &syn::Macro, error: &SyntaxError) -> syn::Error {
    let span = token_span(block.tokens.clone(), error.path()).unwrap_or_else(|| block.span());
    syn::Error::new(span, format!("invalid `css!` block: {}", error.message()))
}

fn token_span(stream: TokenStream, path: &[usize]) -> Option<proc_macro2::Span> {
    let mut current = stream;
    for (depth, index) in path.iter().enumerate() {
        let tree = current.into_iter().nth(*index)?;
        if depth + 1 == path.len() {
            return Some(tree.span());
        }
        match tree {
            TokenTree::Group(group) => current = group.stream(),
            _ => return None,
        }
    }
    None
}

/// token 流是否以 `scope =` 开头；`r#scope` 是同一个名字。
fn starts_with_scope(tokens: &TokenStream) -> bool {
    let mut trees = tokens.clone().into_iter();
    matches!(
        (trees.next(), trees.next()),
        (Some(TokenTree::Ident(name)), Some(TokenTree::Punct(punct)))
            if is_ident(&name, "scope") && punct.as_char() == '='
    )
}

fn combine(errors: Vec<syn::Error>) -> Option<syn::Error> {
    let mut errors = errors.into_iter();
    let mut combined = errors.next()?;
    for error in errors {
        combined.combine(error);
    }
    Some(combined)
}
