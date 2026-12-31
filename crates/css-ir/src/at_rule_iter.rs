//! `@media`、`@container` 与 `@supports` 递归条件 AST 的迭代式 trait 实现与求值。
//!
//! [`MediaCondition`]、[`ContainerCondition`] 与 [`SupportsCondition`] 均为公开可构造的
//! 递归枚举；本模块用显式堆工作栈替代编译器生成的递归 `Drop`/`Clone`/`PartialEq`/`Debug`
//! 及 [`SupportsCondition::evaluate`]，避免深层手工构造树触发调用栈溢出。

use std::fmt;

use crate::at_rule::{ContainerCondition, MediaCondition, SupportsCondition};

impl Drop for MediaCondition {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Feature(_) | Self::GeneralEnclosed => return,
            Self::Not(inner) => {
                let dummy = Self::And(Vec::new());
                stack.push(std::mem::replace(inner.as_mut(), dummy));
            }
            Self::And(items) | Self::Or(items) => stack.append(items),
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Feature(_) | Self::GeneralEnclosed => {}
                Self::Not(inner) => {
                    let dummy = Self::And(Vec::new());
                    stack.push(std::mem::replace(inner.as_mut(), dummy));
                }
                Self::And(items) | Self::Or(items) => stack.append(items),
            }
        }
    }
}

impl Clone for MediaCondition {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit(&'a MediaCondition),
            Not,
            And(usize),
            Or(usize),
        }
        let mut frames = vec![Frame::Visit(self)];
        let mut values = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit(node) => match node {
                    Self::Feature(f) => values.push(Self::Feature(f.clone())),
                    Self::GeneralEnclosed => values.push(Self::GeneralEnclosed),
                    Self::Not(inner) => {
                        frames.push(Frame::Not);
                        frames.push(Frame::Visit(inner));
                    }
                    Self::And(items) => {
                        frames.push(Frame::And(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                    Self::Or(items) => {
                        frames.push(Frame::Or(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                },
                Frame::Not => {
                    let inner = values.pop().unwrap_or_else(|| Self::And(Vec::new()));
                    values.push(Self::Not(Box::new(inner)));
                }
                Frame::And(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::And(items));
                }
                Frame::Or(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::Or(items));
                }
            }
        }
        values.pop().unwrap_or_else(|| Self::And(Vec::new()))
    }
}

impl PartialEq for MediaCondition {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Self::Feature(fa), Self::Feature(fb)) => {
                    if fa != fb {
                        return false;
                    }
                }
                (Self::GeneralEnclosed, Self::GeneralEnclosed) => {}
                (Self::Not(ia), Self::Not(ib)) => stack.push((ia, ib)),
                (Self::And(va), Self::And(vb)) | (Self::Or(va), Self::Or(vb)) => {
                    if va.len() != vb.len() {
                        return false;
                    }
                    for (ia, ib) in va.iter().zip(vb.iter()).rev() {
                        stack.push((ia, ib));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl fmt::Debug for MediaCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Node(&'a MediaCondition),
            Text(&'static str),
        }
        let mut stack = vec![Op::Node(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(s) => f.write_str(s)?,
                Op::Node(node) => match node {
                    Self::Feature(feat) => write!(f, "Feature({feat:?})")?,
                    Self::GeneralEnclosed => f.write_str("GeneralEnclosed")?,
                    Self::Not(inner) => {
                        f.write_str("Not(")?;
                        stack.push(Op::Text(")"));
                        stack.push(Op::Node(inner));
                    }
                    Self::And(items) => {
                        f.write_str("And([")?;
                        stack.push(Op::Text("])"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(Op::Node(item));
                            if idx > 0 {
                                stack.push(Op::Text(", "));
                            }
                        }
                    }
                    Self::Or(items) => {
                        f.write_str("Or([")?;
                        stack.push(Op::Text("])"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(Op::Node(item));
                            if idx > 0 {
                                stack.push(Op::Text(", "));
                            }
                        }
                    }
                },
            }
        }
        Ok(())
    }
}

impl Drop for ContainerCondition {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Feature(_) => return,
            Self::Not(inner) => {
                let dummy = Self::And(Vec::new());
                stack.push(std::mem::replace(inner.as_mut(), dummy));
            }
            Self::And(items) | Self::Or(items) => stack.append(items),
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Feature(_) => {}
                Self::Not(inner) => {
                    let dummy = Self::And(Vec::new());
                    stack.push(std::mem::replace(inner.as_mut(), dummy));
                }
                Self::And(items) | Self::Or(items) => stack.append(items),
            }
        }
    }
}

impl Clone for ContainerCondition {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit(&'a ContainerCondition),
            Not,
            And(usize),
            Or(usize),
        }
        let mut frames = vec![Frame::Visit(self)];
        let mut values = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit(node) => match node {
                    Self::Feature(f) => values.push(Self::Feature(f.clone())),
                    Self::Not(inner) => {
                        frames.push(Frame::Not);
                        frames.push(Frame::Visit(inner));
                    }
                    Self::And(items) => {
                        frames.push(Frame::And(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                    Self::Or(items) => {
                        frames.push(Frame::Or(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                },
                Frame::Not => {
                    let inner = values.pop().unwrap_or_else(|| Self::And(Vec::new()));
                    values.push(Self::Not(Box::new(inner)));
                }
                Frame::And(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::And(items));
                }
                Frame::Or(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::Or(items));
                }
            }
        }
        values.pop().unwrap_or_else(|| Self::And(Vec::new()))
    }
}

impl PartialEq for ContainerCondition {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Self::Feature(fa), Self::Feature(fb)) => {
                    if fa != fb {
                        return false;
                    }
                }
                (Self::Not(ia), Self::Not(ib)) => stack.push((ia, ib)),
                (Self::And(va), Self::And(vb)) | (Self::Or(va), Self::Or(vb)) => {
                    if va.len() != vb.len() {
                        return false;
                    }
                    for (ia, ib) in va.iter().zip(vb.iter()).rev() {
                        stack.push((ia, ib));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl fmt::Debug for ContainerCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Node(&'a ContainerCondition),
            Text(&'static str),
        }
        let mut stack = vec![Op::Node(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(s) => f.write_str(s)?,
                Op::Node(node) => match node {
                    Self::Feature(feat) => write!(f, "Feature({feat:?})")?,
                    Self::Not(inner) => {
                        f.write_str("Not(")?;
                        stack.push(Op::Text(")"));
                        stack.push(Op::Node(inner));
                    }
                    Self::And(items) => {
                        f.write_str("And([")?;
                        stack.push(Op::Text("])"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(Op::Node(item));
                            if idx > 0 {
                                stack.push(Op::Text(", "));
                            }
                        }
                    }
                    Self::Or(items) => {
                        f.write_str("Or([")?;
                        stack.push(Op::Text("])"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(Op::Node(item));
                            if idx > 0 {
                                stack.push(Op::Text(", "));
                            }
                        }
                    }
                },
            }
        }
        Ok(())
    }
}

impl Drop for SupportsCondition {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Not(inner) => {
                stack.push(std::mem::replace(inner.as_mut(), Self::GeneralEnclosed));
            }
            Self::And(lhs, rhs) | Self::Or(lhs, rhs) => {
                stack.push(std::mem::replace(lhs.as_mut(), Self::GeneralEnclosed));
                stack.push(std::mem::replace(rhs.as_mut(), Self::GeneralEnclosed));
            }
            Self::Declaration { .. }
            | Self::Selector(_)
            | Self::FontTech(_)
            | Self::FontFormat(_)
            | Self::GeneralEnclosed => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Not(inner) => {
                    stack.push(std::mem::replace(inner.as_mut(), Self::GeneralEnclosed));
                }
                Self::And(lhs, rhs) | Self::Or(lhs, rhs) => {
                    stack.push(std::mem::replace(lhs.as_mut(), Self::GeneralEnclosed));
                    stack.push(std::mem::replace(rhs.as_mut(), Self::GeneralEnclosed));
                }
                Self::Declaration { .. }
                | Self::Selector(_)
                | Self::FontTech(_)
                | Self::FontFormat(_)
                | Self::GeneralEnclosed => {}
            }
        }
    }
}

impl Clone for SupportsCondition {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit(&'a SupportsCondition),
            Not,
            And,
            Or,
        }
        let mut frames = vec![Frame::Visit(self)];
        let mut values = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit(node) => match node {
                    Self::Declaration { property, value } => values.push(Self::Declaration {
                        property: property.clone(),
                        value: value.clone(),
                    }),
                    Self::Selector(s) => values.push(Self::Selector(s.clone())),
                    Self::FontTech(t) => values.push(Self::FontTech(t.clone())),
                    Self::FontFormat(fmt) => values.push(Self::FontFormat(fmt.clone())),
                    Self::GeneralEnclosed => values.push(Self::GeneralEnclosed),
                    Self::Not(inner) => {
                        frames.push(Frame::Not);
                        frames.push(Frame::Visit(inner));
                    }
                    Self::And(lhs, rhs) => {
                        frames.push(Frame::And);
                        frames.push(Frame::Visit(rhs));
                        frames.push(Frame::Visit(lhs));
                    }
                    Self::Or(lhs, rhs) => {
                        frames.push(Frame::Or);
                        frames.push(Frame::Visit(rhs));
                        frames.push(Frame::Visit(lhs));
                    }
                },
                Frame::Not => {
                    let inner = values.pop().unwrap_or(Self::GeneralEnclosed);
                    values.push(Self::Not(Box::new(inner)));
                }
                Frame::And => {
                    let rhs = values.pop().unwrap_or(Self::GeneralEnclosed);
                    let lhs = values.pop().unwrap_or(Self::GeneralEnclosed);
                    values.push(Self::And(Box::new(lhs), Box::new(rhs)));
                }
                Frame::Or => {
                    let rhs = values.pop().unwrap_or(Self::GeneralEnclosed);
                    let lhs = values.pop().unwrap_or(Self::GeneralEnclosed);
                    values.push(Self::Or(Box::new(lhs), Box::new(rhs)));
                }
            }
        }
        values.pop().unwrap_or(Self::GeneralEnclosed)
    }
}

impl PartialEq for SupportsCondition {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (
                    Self::Declaration {
                        property: pa,
                        value: va,
                    },
                    Self::Declaration {
                        property: pb,
                        value: vb,
                    },
                ) => {
                    if pa != pb || va != vb {
                        return false;
                    }
                }
                (Self::Selector(sa), Self::Selector(sb)) => {
                    if sa != sb {
                        return false;
                    }
                }
                (Self::FontTech(ta), Self::FontTech(tb)) => {
                    if ta != tb {
                        return false;
                    }
                }
                (Self::FontFormat(fa), Self::FontFormat(fb)) => {
                    if fa != fb {
                        return false;
                    }
                }
                (Self::GeneralEnclosed, Self::GeneralEnclosed) => {}
                (Self::Not(ia), Self::Not(ib)) => stack.push((ia, ib)),
                (Self::And(la, ra), Self::And(lb, rb)) | (Self::Or(la, ra), Self::Or(lb, rb)) => {
                    stack.push((ra, rb));
                    stack.push((la, lb));
                }
                _ => return false,
            }
        }
        true
    }
}

impl fmt::Debug for SupportsCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Node(&'a SupportsCondition),
            Text(&'static str),
        }
        let mut stack = vec![Op::Node(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(s) => f.write_str(s)?,
                Op::Node(node) => match node {
                    Self::Declaration { property, value } => write!(
                        f,
                        "Declaration {{ property: {property:?}, value: {value:?} }}"
                    )?,
                    Self::Selector(sel) => write!(f, "Selector({sel:?})")?,
                    Self::FontTech(tech) => write!(f, "FontTech({tech:?})")?,
                    Self::FontFormat(fmt) => write!(f, "FontFormat({fmt:?})")?,
                    Self::GeneralEnclosed => f.write_str("GeneralEnclosed")?,
                    Self::Not(inner) => {
                        f.write_str("Not(")?;
                        stack.push(Op::Text(")"));
                        stack.push(Op::Node(inner));
                    }
                    Self::And(lhs, rhs) => {
                        f.write_str("And(")?;
                        stack.push(Op::Text(")"));
                        stack.push(Op::Node(rhs));
                        stack.push(Op::Text(", "));
                        stack.push(Op::Node(lhs));
                    }
                    Self::Or(lhs, rhs) => {
                        f.write_str("Or(")?;
                        stack.push(Op::Text(")"));
                        stack.push(Op::Node(rhs));
                        stack.push(Op::Text(", "));
                        stack.push(Op::Node(lhs));
                    }
                },
            }
        }
        Ok(())
    }
}

impl SupportsCondition {
    /// 在展开期对 `@supports` 条件求值（迭代栈实现，保持与 `&&`/`||` 一致的短路语义且免疫深树栈溢出）。
    pub fn evaluate(
        &self,
        supports_decl: &impl Fn(&str, &str) -> bool,
        supports_selector: &impl Fn(&str) -> bool,
    ) -> bool {
        self.evaluate_with_fonts(supports_decl, supports_selector, &|_| false, &|_| false)
    }

    /// 在展开期对 `@supports` 条件求值（含 CSS Conditional Rules 5 `font-tech(...)` 与 `font-format(...)`）。
    pub fn evaluate_with_fonts(
        &self,
        supports_decl: &impl Fn(&str, &str) -> bool,
        supports_selector: &impl Fn(&str) -> bool,
        supports_font_tech: &impl Fn(&str) -> bool,
        supports_font_format: &impl Fn(&str) -> bool,
    ) -> bool {
        enum Frame<'a> {
            Eval(&'a SupportsCondition),
            ApplyNot,
            AndAfterLhs(&'a SupportsCondition),
            OrAfterLhs(&'a SupportsCondition),
        }
        let mut frames = vec![Frame::Eval(self)];
        let mut results: Vec<bool> = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Eval(node) => match node {
                    Self::Declaration { property, value } => {
                        results.push(supports_decl(property, value));
                    }
                    Self::Selector(sel) => results.push(supports_selector(sel)),
                    Self::FontTech(tech) => results.push(supports_font_tech(tech)),
                    Self::FontFormat(fmt) => results.push(supports_font_format(fmt)),
                    Self::GeneralEnclosed => results.push(false),
                    Self::Not(inner) => {
                        frames.push(Frame::ApplyNot);
                        frames.push(Frame::Eval(inner));
                    }
                    Self::And(lhs, rhs) => {
                        frames.push(Frame::AndAfterLhs(rhs));
                        frames.push(Frame::Eval(lhs));
                    }
                    Self::Or(lhs, rhs) => {
                        frames.push(Frame::OrAfterLhs(rhs));
                        frames.push(Frame::Eval(lhs));
                    }
                },
                Frame::ApplyNot => {
                    if let Some(v) = results.last_mut() {
                        *v = !*v;
                    }
                }
                Frame::AndAfterLhs(rhs) => {
                    let lhs_val = results.pop().unwrap_or(false);
                    if lhs_val {
                        frames.push(Frame::Eval(rhs));
                    } else {
                        results.push(false);
                    }
                }
                Frame::OrAfterLhs(rhs) => {
                    let lhs_val = results.pop().unwrap_or(false);
                    if lhs_val {
                        results.push(true);
                    } else {
                        frames.push(Frame::Eval(rhs));
                    }
                }
            }
        }
        results.pop().unwrap_or(false)
    }
}
