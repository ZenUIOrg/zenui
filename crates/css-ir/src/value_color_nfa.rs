//! 纯 AST 级 CSS Color 4/5 通道与 `color-mix()` 位掩码 NFA 校验器（零词法/解析器依赖）。

use crate::value::{ColorSpace, CssValue, HueInterpolationMethod, ListSeparator};

/// CSS Color 4/5 通道槽位文法种类（供空间与逗号通道可达性 NFA 共享）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorChannelSlot {
    /// `<number> | <percentage>`（空格语法下可含 `none` 与相对颜色关键字）。
    NumPct,
    /// `<angle> | <number>`（`hsl`/`hwb`/`oklch`/`lch` 的色相槽）。
    AngleNum,
    /// 纯 `<number>`（传统逗号 `rgb()` 全数值分支）。
    NumOnly,
    /// 纯 `<percentage>`（传统逗号 `rgb()` 全百分比分支与 `hsl()` 的 S/L 槽）。
    PctOnly,
}

fn space_slice(v: &CssValue) -> Option<&[CssValue]> {
    match v {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => Some(items.as_slice()),
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
        | CssValue::Empty => None,
        other => Some(std::slice::from_ref(other)),
    }
}

fn has_direct_var(v: &CssValue) -> bool {
    space_slice(v).is_some_and(|items| items.iter().any(|it| matches!(it, CssValue::Var { .. })))
}

fn value_has_top_level_slash(v: &CssValue) -> bool {
    match v {
        CssValue::Delim('/') => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .any(|item| matches!(item, CssValue::Delim('/'))),
        _ => false,
    }
}

/// 用 6 状态位掩码 NFA 判定 CSS Color 4/5 空格语法通道序列（含可选字面 `/` 与 `var()`）是否存在合法展开。
///
/// 状态集合 `{S0, S1, S2, DONE3, AFTER_SLASH, DONE4}` 按线性顺序编码为 6 位掩码；
/// 每个 `var()` 沿合法槽位做传递闭包（存在字面 `/` 时禁止 `var()` 再引入第二个 `/`），
/// 从而同时保证左端、右端、中间槽位与数量上界的完备性与可靠性。
pub fn check_color_space_nfa(
    channels: &[CssValue],
    after_slash: Option<&[CssValue]>,
    slots: [ColorChannelSlot; 3],
    prefix_has_var: bool,
    matches_slot: impl Fn(&CssValue, ColorChannelSlot) -> bool,
) -> bool {
    const S0: u8 = 1 << 0;
    const S1: u8 = 1 << 1;
    const S2: u8 = 1 << 2;
    const DONE3: u8 = 1 << 3;
    const AFTER_SLASH: u8 = 1 << 4;
    const DONE4: u8 = 1 << 5;
    const PRE_MASK: u8 = S0 | S1 | S2 | DONE3;
    const ALL_MASK: u8 = PRE_MASK | AFTER_SLASH | DONE4;

    let var_closure = |mask: u8, allow_slash: bool| -> u8 {
        if mask == 0 {
            return 0;
        }
        if allow_slash {
            let low = mask.trailing_zeros();
            mask | (ALL_MASK & !((1u8 << low) - 1))
        } else {
            let mut out = mask;
            let pre = out & PRE_MASK;
            if pre != 0 {
                let low = pre.trailing_zeros();
                out |= PRE_MASK & !((1u8 << low) - 1);
            }
            if out & AFTER_SLASH != 0 {
                out |= DONE4;
            }
            out
        }
    };

    let step_token = |mask: u8, tok: &CssValue, allow_slash: bool| -> u8 {
        if matches!(tok, CssValue::Var { .. }) {
            return var_closure(mask, allow_slash);
        }
        let mut next = 0u8;
        if mask & S0 != 0 && matches_slot(tok, slots[0]) {
            next |= S1;
        }
        if mask & S1 != 0 && matches_slot(tok, slots[1]) {
            next |= S2;
        }
        if mask & S2 != 0 && matches_slot(tok, slots[2]) {
            next |= DONE3;
        }
        if mask & AFTER_SLASH != 0 && matches_slot(tok, ColorChannelSlot::NumPct) {
            next |= DONE4;
        }
        next
    };

    let allow_slash = after_slash.is_none();
    let mut state = if prefix_has_var {
        var_closure(S0, allow_slash)
    } else {
        S0
    };
    for tok in channels {
        state = step_token(state, tok, allow_slash);
        if state == 0 {
            return false;
        }
    }
    if let Some(after) = after_slash {
        if after.is_empty() || state & DONE3 == 0 {
            return false;
        }
        state = AFTER_SLASH;
        for tok in after {
            state = step_token(state, tok, false);
            if state == 0 {
                return false;
            }
        }
        state & DONE4 != 0
    } else {
        state & (DONE3 | DONE4) != 0
    }
}

/// 用 8 状态位掩码 NFA 判定传统逗号 `rgb()`/`rgba()`/`hsl()`/`hsla()`（2–4 段含直接 `var()`）
/// 是否存在合法展开：对 `hsl` 强制 `[AngleNum, PctOnly, PctOnly, NumPct]`，对 `rgb` 分别检测
/// 全数值与全百分比两种模式（alpha 槽均接受 `NumPct`）。
pub fn check_color_legacy_comma_nfa(
    args: &[CssValue],
    is_hsl: bool,
    matches_slot: impl Fn(&CssValue, ColorChannelSlot) -> bool,
) -> bool {
    const E0: u8 = 1 << 0;
    const F0: u8 = 1 << 1;
    const E1: u8 = 1 << 2;
    const F1: u8 = 1 << 3;
    const E2: u8 = 1 << 4;
    const F2: u8 = 1 << 5;
    const E3: u8 = 1 << 6;
    const F3: u8 = 1 << 7;

    if !(2..=4).contains(&args.len())
        || args.iter().any(value_has_top_level_slash)
        || !args.iter().any(has_direct_var)
    {
        return false;
    }

    let run_mode = |slots: [ColorChannelSlot; 4]| -> bool {
        let mut state: u8 = E0;
        for (arg_idx, arg) in args.iter().enumerate() {
            if arg_idx > 0 {
                let mut after_comma = 0u8;
                if state & F0 != 0 {
                    after_comma |= E1;
                }
                if state & F1 != 0 {
                    after_comma |= E2;
                }
                if state & F2 != 0 {
                    after_comma |= E3;
                }
                state = after_comma;
                if state == 0 {
                    return false;
                }
            }
            let Some(items) = space_slice(arg) else {
                return false;
            };
            for tok in items {
                if matches!(tok, CssValue::Var { .. }) {
                    // `var()` 可展开为空白、当前槽值、逗号及任意后续槽值，闭包即全部高位状态。
                    let low = state.trailing_zeros();
                    state |= !((1u8 << low) - 1);
                } else {
                    let mut next = 0u8;
                    if state & E0 != 0 && matches_slot(tok, slots[0]) {
                        next |= F0;
                    }
                    if state & E1 != 0 && matches_slot(tok, slots[1]) {
                        next |= F1;
                    }
                    if state & E2 != 0 && matches_slot(tok, slots[2]) {
                        next |= F2;
                    }
                    if state & E3 != 0 && matches_slot(tok, slots[3]) {
                        next |= F3;
                    }
                    state = next;
                    if state == 0 {
                        return false;
                    }
                }
            }
        }
        state & (F2 | F3) != 0
    };

    if is_hsl {
        run_mode([
            ColorChannelSlot::AngleNum,
            ColorChannelSlot::PctOnly,
            ColorChannelSlot::PctOnly,
            ColorChannelSlot::NumPct,
        ])
    } else {
        run_mode([
            ColorChannelSlot::NumOnly,
            ColorChannelSlot::NumOnly,
            ColorChannelSlot::NumOnly,
            ColorChannelSlot::NumPct,
        ]) || run_mode([
            ColorChannelSlot::PctOnly,
            ColorChannelSlot::PctOnly,
            ColorChannelSlot::PctOnly,
            ColorChannelSlot::NumPct,
        ])
    }
}

/// 用 13 状态位掩码 NFA 判定含直接 `var()` 的 CSS Color 4/5 `color-mix()` 参数序列（1–3 段逗号实参）
/// 是否存在合法展开：严格区分矩形/极坐标插值色域（禁止矩形色域携带色相插值、`in`/色域重复、缺失 `hue`）
/// 与两段色标槽（每段至多一个 `<color>` 与一个 `[0%, 100%]` 百分比，总色标数固定为 2）。
pub fn check_color_mix_nfa(
    args: &[CssValue],
    is_color: impl Fn(&CssValue) -> bool,
    is_pct: impl Fn(&CssValue) -> bool,
) -> bool {
    const M_START: u16 = 1 << 0;
    const M_IN: u16 = 1 << 1;
    const M_POLAR: u16 = 1 << 2;
    const M_HUE_METHOD: u16 = 1 << 3;
    const M_DONE: u16 = 1 << 4;
    const S1_E: u16 = 1 << 5;
    const S1_C: u16 = 1 << 6;
    const S1_P: u16 = 1 << 7;
    const S1_CP: u16 = 1 << 8;
    const S2_E: u16 = 1 << 9;
    const S2_C: u16 = 1 << 10;
    const S2_P: u16 = 1 << 11;
    const S2_CP: u16 = 1 << 12;

    if !(1..=3).contains(&args.len()) || !args.iter().any(has_direct_var) {
        return false;
    }

    let step_any = |m: u16| -> u16 {
        let mut out = 0u16;
        if m & M_START != 0 {
            out |= M_IN;
        }
        if m & M_IN != 0 {
            out |= M_POLAR | M_DONE;
        }
        if m & M_POLAR != 0 {
            out |= M_HUE_METHOD | S1_E;
        }
        if m & M_HUE_METHOD != 0 {
            out |= M_DONE;
        }
        if m & M_DONE != 0 {
            out |= S1_E;
        }
        if m & S1_E != 0 {
            out |= S1_C | S1_P;
        }
        if m & S1_C != 0 {
            out |= S1_CP | S2_E;
        }
        if m & S1_P != 0 {
            out |= S1_CP;
        }
        if m & S1_CP != 0 {
            out |= S2_E;
        }
        if m & S2_E != 0 {
            out |= S2_C | S2_P;
        }
        if m & (S2_C | S2_P) != 0 {
            out |= S2_CP;
        }
        out
    };

    let var_closure = |mut m: u16| -> u16 {
        loop {
            let next = m | step_any(m);
            if next == m {
                return m;
            }
            m = next;
        }
    };

    let mut state: u16 = M_START | S1_E;
    for (arg_idx, arg) in args.iter().enumerate() {
        if arg_idx > 0 {
            let mut after_comma = 0u16;
            if state & (M_POLAR | M_DONE) != 0 {
                after_comma |= S1_E;
            }
            if state & (S1_C | S1_CP) != 0 {
                after_comma |= S2_E;
            }
            state = after_comma;
            if state == 0 {
                return false;
            }
        }
        let Some(items) = space_slice(arg) else {
            return false;
        };
        for tok in items {
            if matches!(tok, CssValue::Var { .. }) {
                state = var_closure(state);
                continue;
            }
            let mut next = 0u16;
            if let CssValue::Ident(kw) = tok {
                let lower = kw.to_ascii_lowercase();
                if state & M_START != 0 && lower == "in" {
                    next |= M_IN;
                }
                if state & M_IN != 0
                    && let Some(cs) = ColorSpace::from_css(&lower)
                {
                    next |= if cs.is_polar() { M_POLAR } else { M_DONE };
                }
                if state & M_POLAR != 0 && HueInterpolationMethod::from_css(&lower).is_some() {
                    next |= M_HUE_METHOD;
                }
                if state & M_HUE_METHOD != 0 && lower == "hue" {
                    next |= M_DONE;
                }
            }
            if is_color(tok) {
                if state & S1_E != 0 {
                    next |= S1_C;
                }
                if state & S1_P != 0 {
                    next |= S1_CP;
                }
                if state & S2_E != 0 {
                    next |= S2_C;
                }
                if state & S2_P != 0 {
                    next |= S2_CP;
                }
            }
            if is_pct(tok) {
                if state & S1_E != 0 {
                    next |= S1_P;
                }
                if state & S1_C != 0 {
                    next |= S1_CP;
                }
                if state & S2_E != 0 {
                    next |= S2_P;
                }
                if state & S2_C != 0 {
                    next |= S2_CP;
                }
            }
            state = next;
            if state == 0 {
                return false;
            }
        }
    }
    state & (S2_C | S2_CP) != 0
}
