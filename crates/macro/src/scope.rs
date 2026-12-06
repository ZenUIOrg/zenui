//! `css!` 作用域表：`#[component]` 的函数体重写与 `view!` 的作用域传播。
//!
//! 函数式过程宏只看到自己的 token，无法影响后面的 `view!`；作用域由
//! `#[component]` 重写函数体实现：收集函数体里的 `css!` 语句，用
//! `zenui-css` 的扫描器校验块结构并取出选择器声明的 class hook，合成一个
//! 组件级的 `static` 作用域表，再给函数体语句与表达式里的每个 `view!` 注入
//! `scope = <表>;` 前缀。`view!` 为非工具类 token 生成的 const 断言读的正是
//! 这张表。嵌套 item（`fn`、`impl`、`const`、`static`、`mod` …）自带作用域，
//! 里面的 `view!` 不注入。

use proc_macro2::{Delimiter, Group, Spacing, TokenStream, TokenTree};
use quote::{format_ident, quote};
use syn::visit_mut::{self, VisitMut};
use syn::{Block, Expr, Stmt, spanned::Spanned};
use zenui_css::syntax::{
    Delimiter as CssDelimiter, Spacing as CssSpacing, SyntaxError, Token as CssToken,
};

/// 作用域表 `static` 的名字；`#[component]` 声明它，`view!` 的展开引用它。
pub(crate) const SCOPE_CONST: &str = "__ZENUI_SCOPE";

/// 宏路径的最后一段是否是给定的名字。
pub(crate) fn is_macro(mac: &syn::Macro, name: &str) -> bool {
    mac.path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == name)
}

/// 收集函数体里的 `css!` 语句并把它们移除。
pub(crate) struct ScopeCollector {
    blocks: Vec<syn::Macro>,
    errors: Vec<syn::Error>,
}

impl ScopeCollector {
    /// 空收集器。
    pub(crate) fn new() -> Self {
        Self {
            blocks: Vec::new(),
            errors: Vec::new(),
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
        if let Stmt::Macro(stmt_macro) = stmt
            && is_macro(&stmt_macro.mac, "css")
        {
            if let Some(attribute) = stmt_macro.attrs.first() {
                // 属性宏先于 `cfg` 生效：语句被移除，属性永远不会被应用。带
                // `#[cfg]` 的块照样声明 hook、照样在展开期校验，所以拒绝。
                self.errors.push(syn::Error::new_spanned(
                    attribute,
                    "`css!` does not accept attributes: `#[cfg(…)]` and other attributes on a \
                     `css!` statement are not applied, because `#[component]` removes the \
                     statement before `cfg` runs; put the condition on the whole component, or \
                     keep the condition inside the block with `@media`, `@container` or \
                     `@supports`",
                ));
                return;
            }
            self.blocks.push(stmt_macro.mac.clone());
            *stmt = Stmt::Expr(Expr::Verbatim(TokenStream::new()), None);
            return;
        }
        visit_mut::visit_stmt_mut(self, stmt);
    }

    fn visit_expr_macro_mut(&mut self, expr: &mut syn::ExprMacro) {
        if is_macro(&expr.mac, "css") {
            self.errors.push(syn::Error::new_spanned(
                &expr.mac,
                "`css!` must be a statement in a `#[component]` function",
            ));
            return;
        }
        visit_mut::visit_expr_macro_mut(self, expr);
    }
}

/// 给函数体里每个宏调用的 token 套上作用域规则。
pub(crate) struct ScopeInjector<'a> {
    scope: &'a syn::Path,
    errors: Vec<syn::Error>,
}

impl<'a> ScopeInjector<'a> {
    /// 注入器。
    pub(crate) fn new(scope: &'a syn::Path) -> Self {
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
            rewrite_view(mac.tokens.clone(), self.scope, mac.path.span())
        } else if is_macro(mac, "css") {
            Err(syn::Error::new_spanned(
                &*mac,
                "`css!` must be a statement in a `#[component]` function",
            ))
        } else {
            rewrite_tokens(mac.tokens.clone(), self.scope)
        };
        match result {
            Ok(tokens) => mac.tokens = tokens,
            Err(error) => self.errors.push(error),
        }
    }
}

/// 重写 `#[component]` 的函数体：移除 `css!` 语句并返回作用域表常量的声明。
///
/// 函数体里没有 `css!` 时返回空 token，函数体保持原样。
pub(crate) fn rewrite_component_body(
    block: &mut Block,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let mut collector = ScopeCollector::new();
    collector.visit_block_mut(block);
    let blocks = collector.finish()?;
    if blocks.is_empty() {
        return Ok(TokenStream::new());
    }
    let hooks = hooks_of(&blocks)?;
    let scope: syn::Path = syn::parse_str(SCOPE_CONST).expect("a plain identifier is a path");
    let mut injector = ScopeInjector::new(&scope);
    injector.visit_block_mut(block);
    injector.finish()?;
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
/// 语法树看不到宏的 token 内部，模板里嵌套的 `view!`、其它宏 token 里的
/// `view!` 与 `css!` 只能在 token 层识别：`名字` `!` 加一个括号组。
///
/// - `css ! { … }` 藏在 token 里时报错：它不是函数体的语句，作用域表收集不到
///   它。
/// - `view ! { … }` 补上 `scope = <表>;` 前缀；已经自带前缀时报错。补完不再
///   往里递归，那一层由这次 `view!` 展开时自己处理。
/// - 其它括号组继续递归。
pub(crate) fn rewrite_tokens(stream: TokenStream, scope: &syn::Path) -> syn::Result<TokenStream> {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    let mut output = Vec::with_capacity(trees.len());
    let mut index = 0;
    while index < trees.len() {
        let invoked = matches!(trees.get(index + 1), Some(TokenTree::Punct(punct)) if punct.as_char() == '!')
            && matches!(trees.get(index + 2), Some(TokenTree::Group(_)));
        let name = match &trees[index] {
            TokenTree::Ident(name) if invoked => Some(name.to_string()),
            _ => None,
        };
        match name.as_deref() {
            Some("css") => {
                return Err(syn::Error::new(
                    trees[index].span(),
                    "`css!` must be a statement in a `#[component]` function",
                ));
            }
            Some("view") => {
                let Some(TokenTree::Group(group)) = trees.get(index + 2) else {
                    unreachable!("a macro invocation ends in a group");
                };
                let inner = rewrite_view(group.stream(), scope, trees[index].span())?;
                output.push(trees[index].clone());
                output.push(trees[index + 1].clone());
                output.push(TokenTree::Group(Group::new(group.delimiter(), inner)));
                index += 3;
            }
            _ => {
                match &trees[index] {
                    TokenTree::Group(group) => {
                        let inner = rewrite_tokens(group.stream(), scope)?;
                        output.push(TokenTree::Group(Group::new(group.delimiter(), inner)));
                    }
                    other => output.push(other.clone()),
                }
                index += 1;
            }
        }
    }
    Ok(output.into_iter().collect())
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
pub(crate) fn inject_into_tokens(
    stream: TokenStream,
    scope: Option<&syn::Path>,
) -> syn::Result<TokenStream> {
    match scope {
        Some(scope) => rewrite_tokens(stream, scope),
        None => Ok(stream),
    }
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

/// token 流是否以 `scope =` 开头。
fn starts_with_scope(tokens: &TokenStream) -> bool {
    let mut trees = tokens.clone().into_iter();
    matches!(
        (trees.next(), trees.next()),
        (Some(TokenTree::Ident(name)), Some(TokenTree::Punct(punct)))
            if name == "scope" && punct.as_char() == '='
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
