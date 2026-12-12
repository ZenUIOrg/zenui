//! [`PropertySyntax`] 的迭代式标准 trait 实现（`Drop`/`Clone`/`PartialEq`/`Eq`/`Hash`/`Debug`）。
//!
//! [`PropertySyntax`] 为公开可构造递归枚举（`Union(Vec<PropertySyntax>)` /
//! `Multiplier(Box<PropertySyntax>, char)`）；使用显式堆工作栈替代编译器生成的递归实现，
//! 确保调用方构造极深嵌套树时不会触发调用栈溢出。

use std::fmt;
use std::hash::{Hash, Hasher};

use super::sheet::PropertySyntax;

impl Drop for PropertySyntax {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Union(items) => stack.append(items),
            Self::Multiplier(inner, _) => {
                let child = std::mem::replace(inner.as_mut(), Self::Universal);
                stack.push(child);
            }
            _ => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Union(items) => stack.append(items),
                Self::Multiplier(inner, _) => {
                    let child = std::mem::replace(inner.as_mut(), Self::Universal);
                    stack.push(child);
                }
                _ => {}
            }
        }
    }
}

impl Clone for PropertySyntax {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit(&'a PropertySyntax),
            FinishUnion(usize),
            FinishMultiplier(char),
        }
        let mut frames = vec![Frame::Visit(self)];
        let mut values: Vec<PropertySyntax> = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit(node) => match node {
                    PropertySyntax::Universal => values.push(PropertySyntax::Universal),
                    PropertySyntax::Length => values.push(PropertySyntax::Length),
                    PropertySyntax::Percentage => values.push(PropertySyntax::Percentage),
                    PropertySyntax::LengthPercentage => {
                        values.push(PropertySyntax::LengthPercentage);
                    }
                    PropertySyntax::Color => values.push(PropertySyntax::Color),
                    PropertySyntax::Number => values.push(PropertySyntax::Number),
                    PropertySyntax::Integer => values.push(PropertySyntax::Integer),
                    PropertySyntax::Angle => values.push(PropertySyntax::Angle),
                    PropertySyntax::Time => values.push(PropertySyntax::Time),
                    PropertySyntax::Resolution => values.push(PropertySyntax::Resolution),
                    PropertySyntax::CustomIdent => values.push(PropertySyntax::CustomIdent),
                    PropertySyntax::StringVal => values.push(PropertySyntax::StringVal),
                    PropertySyntax::Url => values.push(PropertySyntax::Url),
                    PropertySyntax::Image => values.push(PropertySyntax::Image),
                    PropertySyntax::TransformFunction => {
                        values.push(PropertySyntax::TransformFunction);
                    }
                    PropertySyntax::TransformList => values.push(PropertySyntax::TransformList),
                    PropertySyntax::Ident(s) => values.push(PropertySyntax::Ident(s.clone())),
                    PropertySyntax::Union(items) => {
                        frames.push(Frame::FinishUnion(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                    PropertySyntax::Multiplier(inner, ch) => {
                        frames.push(Frame::FinishMultiplier(*ch));
                        frames.push(Frame::Visit(inner));
                    }
                },
                Frame::FinishUnion(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(PropertySyntax::Union(items));
                }
                Frame::FinishMultiplier(ch) => {
                    let inner = values.pop().unwrap_or(PropertySyntax::Universal);
                    values.push(PropertySyntax::Multiplier(Box::new(inner), ch));
                }
            }
        }
        values.pop().unwrap_or(PropertySyntax::Universal)
    }
}

impl PartialEq for PropertySyntax {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Self::Universal, Self::Universal)
                | (Self::Length, Self::Length)
                | (Self::Percentage, Self::Percentage)
                | (Self::LengthPercentage, Self::LengthPercentage)
                | (Self::Color, Self::Color)
                | (Self::Number, Self::Number)
                | (Self::Integer, Self::Integer)
                | (Self::Angle, Self::Angle)
                | (Self::Time, Self::Time)
                | (Self::Resolution, Self::Resolution)
                | (Self::CustomIdent, Self::CustomIdent)
                | (Self::StringVal, Self::StringVal)
                | (Self::Url, Self::Url)
                | (Self::Image, Self::Image)
                | (Self::TransformFunction, Self::TransformFunction)
                | (Self::TransformList, Self::TransformList) => {}
                (Self::Ident(sa), Self::Ident(sb)) => {
                    if sa != sb {
                        return false;
                    }
                }
                (Self::Union(va), Self::Union(vb)) => {
                    if va.len() != vb.len() {
                        return false;
                    }
                    for (ia, ib) in va.iter().zip(vb.iter()).rev() {
                        stack.push((ia, ib));
                    }
                }
                (Self::Multiplier(ia, ca), Self::Multiplier(ib, cb)) => {
                    if ca != cb {
                        return false;
                    }
                    stack.push((ia, ib));
                }
                _ => return false,
            }
        }
        true
    }
}

impl Eq for PropertySyntax {}

impl Hash for PropertySyntax {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            std::mem::discriminant(node).hash(state);
            match node {
                Self::Ident(s) => s.hash(state),
                Self::Union(items) => {
                    items.len().hash(state);
                    for item in items.iter().rev() {
                        stack.push(item);
                    }
                }
                Self::Multiplier(inner, ch) => {
                    ch.hash(state);
                    stack.push(inner);
                }
                _ => {}
            }
        }
    }
}

impl fmt::Debug for PropertySyntax {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Node(&'a PropertySyntax),
            Text(&'static str),
            Char(char),
        }
        let mut stack = vec![Op::Node(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(s) => f.write_str(s)?,
                Op::Char(ch) => write!(f, "{ch:?}")?,
                Op::Node(node) => match node {
                    Self::Universal => f.write_str("Universal")?,
                    Self::Length => f.write_str("Length")?,
                    Self::Percentage => f.write_str("Percentage")?,
                    Self::LengthPercentage => f.write_str("LengthPercentage")?,
                    Self::Color => f.write_str("Color")?,
                    Self::Number => f.write_str("Number")?,
                    Self::Integer => f.write_str("Integer")?,
                    Self::Angle => f.write_str("Angle")?,
                    Self::Time => f.write_str("Time")?,
                    Self::Resolution => f.write_str("Resolution")?,
                    Self::CustomIdent => f.write_str("CustomIdent")?,
                    Self::StringVal => f.write_str("StringVal")?,
                    Self::Url => f.write_str("Url")?,
                    Self::Image => f.write_str("Image")?,
                    Self::TransformFunction => f.write_str("TransformFunction")?,
                    Self::TransformList => f.write_str("TransformList")?,
                    Self::Ident(s) => write!(f, "Ident({s:?})")?,
                    Self::Union(items) => {
                        f.write_str("Union([")?;
                        stack.push(Op::Text("])"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(Op::Node(item));
                            if idx > 0 {
                                stack.push(Op::Text(", "));
                            }
                        }
                    }
                    Self::Multiplier(inner, ch) => {
                        f.write_str("Multiplier(")?;
                        stack.push(Op::Text(")"));
                        stack.push(Op::Char(*ch));
                        stack.push(Op::Text(", "));
                        stack.push(Op::Node(inner));
                    }
                },
            }
        }
        Ok(())
    }
}
