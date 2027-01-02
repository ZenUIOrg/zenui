//! Q8.8 定点图标字节码（15 条操作码）、零 panic 游标解码器与精确三次贝塞尔极值包围盒计算。
//!
//! 所有坐标按 `max(viewbox_w, viewbox_h) == 24.0` 归一化为有符号 Q8.8（`i16`，覆盖 `[-128.0, 127.996]`，
//! 在 1024 px 物理尺寸下精度优于 `0.167 px`）。解码游标严格通过 `slice::split_at_checked` 推进，
//! 零下标索引、零 `.unwrap()`、零 `unsafe`，遇到截断或未知操作码即 fail-closed 返回 `None`。

use crate::icon::Q256_SCALE;

/// 开始新子路径：`(x: i16, y: i16)`（Q8.8 LE）。
pub const OP_MOVE_TO: u8 = 0x01;
/// 直线到：`(x: i16, y: i16)`（Q8.8 LE）。
pub const OP_LINE_TO: u8 = 0x02;
/// 二次贝塞尔：`(cx: i16, cy: i16, x: i16, y: i16)`（Q8.8 LE）。
pub const OP_QUAD_TO: u8 = 0x03;
/// 三次贝塞尔：`(c1x, c1y, c2x, c2y, x, y: i16)`（Q8.8 LE）。
pub const OP_CUBIC_TO: u8 = 0x04;
/// 闭合当前子路径（无载荷）。
pub const OP_CLOSE: u8 = 0x05;
/// 水平直线到：`(x: i16)`（Q8.8 LE，沿用当前 `y`）。
pub const OP_HLINE_TO: u8 = 0x06;
/// 垂直直线到：`(y: i16)`（Q8.8 LE，沿用当前 `x`）。
pub const OP_VLINE_TO: u8 = 0x07;
/// 开始新绘制图层：`(paint_flags: u8)`。
///
/// 位定义：
/// - `bit 0`: 启用填充；
/// - `bit 1`: 启用描边；
/// - `bit 2`: 使用 `even-odd` 填充规则（否则 `non-zero`）；
/// - `bit 3`: 填充色显式指定（否则 `currentColor`）；
/// - `bit 4`: 描边色显式指定（否则 `currentColor`）；
/// - `bit 5`: 图层带不透明度覆盖。
pub const OP_BEGIN_LAYER: u8 = 0x08;
/// 设置当前图层固定填充色：`(r: u8, g: u8, b: u8, a: u8)`（直通 sRGB RGBA8）。
pub const OP_SET_FILL_RGBA: u8 = 0x09;
/// 设置当前图层固定描边色：`(r: u8, g: u8, b: u8, a: u8)`（直通 sRGB RGBA8）。
pub const OP_SET_STROKE_RGBA: u8 = 0x0A;
/// 设置当前图层不透明度：`(fill_opacity: u8, stroke_opacity: u8)`（`0..=255`）。
pub const OP_SET_OPACITY: u8 = 0x0B;
/// 设置当前图层描边宽度：`(width_q256: u16)`（`0` 表示继承 `default_stroke_q256`）。
pub const OP_SET_STROKE_WIDTH: u8 = 0x0C;
/// 设置当前图层线帽与连接方式：`(cap: u8, join: u8)`。
pub const OP_SET_STROKE_STYLE: u8 = 0x0D;
/// 设置当前图层尖角上限：`(limit_q256: u16)`（执行期钳位至 `<= 4.0`）。
pub const OP_SET_MITER_LIMIT: u8 = 0x0E;
/// 显式结束当前绘制图层（无载荷）。
pub const OP_END_LAYER: u8 = 0x0F;

/// 允许的最大尖角连接倍数（与 `IconFlags::HAS_MITER` 边界守卫单源一致）。
pub const MAX_MITER_LIMIT: f32 = 4.0;
/// 允许的最大尖角连接倍数 Q8.8 值（`4.0 * 256 = 1024`）。
pub const MAX_MITER_LIMIT_Q256: u16 = 1024;

/// 描边线帽类型。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum IconCap {
    /// 圆帽（Lucide 默认）。
    #[default]
    Round = 0,
    /// 平帽。
    Butt = 1,
    /// 方帽（无尖角时对应 `IconFlags::HAS_SQUARE_CAP`）。
    Square = 2,
}

impl IconCap {
    /// 从操作码字节解码线帽；未知字节返回 `None`。
    #[must_use]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Round),
            1 => Some(Self::Butt),
            2 => Some(Self::Square),
            _ => None,
        }
    }
}

/// 描边连接类型。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum IconJoin {
    /// 圆角连接（Lucide 默认）。
    #[default]
    Round = 0,
    /// 尖角连接（对应 `IconFlags::HAS_MITER`）。
    Miter = 1,
    /// 斜切连接。
    Bevel = 2,
}

impl IconJoin {
    /// 从操作码字节解码连接方式；未知字节返回 `None`。
    #[must_use]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Round),
            1 => Some(Self::Miter),
            2 => Some(Self::Bevel),
            _ => None,
        }
    }
}

/// 单个图标图层的绘制状态描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IconLayerPaint {
    /// 是否填充。
    pub fill: bool,
    /// 是否描边。
    pub stroke: bool,
    /// 是否使用 `even-odd` 填充规则。
    pub even_odd: bool,
    /// 固定填充色（`None` 表示跟随 `currentColor`）。
    pub fill_rgba: Option<[u8; 4]>,
    /// 固定描边色（`None` 表示跟随 `currentColor`）。
    pub stroke_rgba: Option<[u8; 4]>,
    /// 填充不透明度乘数（`0..=255`）。
    pub fill_opacity: u8,
    /// 描边不透明度乘数（`0..=255`）。
    pub stroke_opacity: u8,
    /// 描边宽度覆盖（Q8.8；`None` 表示继承字形 `default_stroke` 或 CSS `stroke-width`）。
    pub stroke_width_q256: Option<u16>,
    /// 线帽样式。
    pub cap: IconCap,
    /// 连接样式。
    pub join: IconJoin,
    /// 尖角上限（Q8.8，已钳位至 `<= MAX_MITER_LIMIT_Q256`）。
    pub miter_limit_q256: u16,
}

impl Default for IconLayerPaint {
    fn default() -> Self {
        Self {
            fill: false,
            stroke: true,
            even_odd: false,
            fill_rgba: None,
            stroke_rgba: None,
            fill_opacity: 255,
            stroke_opacity: 255,
            stroke_width_q256: None,
            cap: IconCap::Round,
            join: IconJoin::Round,
            miter_limit_q256: MAX_MITER_LIMIT_Q256,
        }
    }
}

impl IconLayerPaint {
    /// 编码 `OP_BEGIN_LAYER` 的 1 字节位标志。
    #[must_use]
    pub const fn to_flags_byte(self) -> u8 {
        let mut b = 0_u8;
        if self.fill {
            b |= 1 << 0;
        }
        if self.stroke {
            b |= 1 << 1;
        }
        if self.even_odd {
            b |= 1 << 2;
        }
        if self.fill_rgba.is_some() {
            b |= 1 << 3;
        }
        if self.stroke_rgba.is_some() {
            b |= 1 << 4;
        }
        if self.fill_opacity != 255 || self.stroke_opacity != 255 {
            b |= 1 << 5;
        }
        b
    }

    /// 由 `OP_BEGIN_LAYER` 位标志初始化基础图层状态（固定色与不透明度由后续状态操作码填充）。
    #[must_use]
    pub const fn from_flags_byte(flags: u8) -> Self {
        Self {
            fill: (flags & (1 << 0)) != 0,
            stroke: (flags & (1 << 1)) != 0,
            even_odd: (flags & (1 << 2)) != 0,
            fill_rgba: None,
            stroke_rgba: None,
            fill_opacity: 255,
            stroke_opacity: 255,
            stroke_width_q256: None,
            cap: IconCap::Round,
            join: IconJoin::Round,
            miter_limit_q256: MAX_MITER_LIMIT_Q256,
        }
    }
}

/// 解码图标字节码时遇到的结构错误（截断、未知操作码或非法枚举）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconBytecodeError {
    /// 载荷提前截断。
    UnexpectedEof,
    /// 遇到未定义的操作码。
    UnknownOpcode(u8),
    /// 操作码携带非法位标志或枚举值。
    InvalidPayload,
}

impl std::fmt::Display for IconBytecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnexpectedEof => f.write_str("unexpected end of icon bytecode"),
            Self::UnknownOpcode(op) => write!(f, "unknown icon bytecode opcode 0x{op:02x}"),
            Self::InvalidPayload => f.write_str("invalid icon bytecode payload"),
        }
    }
}

impl std::error::Error for IconBytecodeError {}

/// 解码后的一条图标字节码操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodedIconOp {
    /// `OP_MOVE_TO`（Q8.8）。
    MoveTo(i16, i16),
    /// `OP_LINE_TO`（Q8.8）。
    LineTo(i16, i16),
    /// `OP_QUAD_TO`（Q8.8）。
    QuadTo(i16, i16, i16, i16),
    /// `OP_CUBIC_TO`（Q8.8）。
    CubicTo(i16, i16, i16, i16, i16, i16),
    /// `OP_CLOSE`。
    Close,
    /// `OP_HLINE_TO`（Q8.8）。
    HLineTo(i16),
    /// `OP_VLINE_TO`（Q8.8）。
    VLineTo(i16),
    /// `OP_BEGIN_LAYER`（原始标志字节）。
    BeginLayer(u8),
    /// `OP_SET_FILL_RGBA`。
    SetFillRgba([u8; 4]),
    /// `OP_SET_STROKE_RGBA`。
    SetStrokeRgba([u8; 4]),
    /// `OP_SET_OPACITY`（`fill_opacity`, `stroke_opacity`）。
    SetOpacity(u8, u8),
    /// `OP_SET_STROKE_WIDTH`（Q8.8，`0` 表示继承默认）。
    SetStrokeWidth(u16),
    /// `OP_SET_STROKE_STYLE`。
    SetStrokeStyle(IconCap, IconJoin),
    /// `OP_SET_MITER_LIMIT`（已钳位至 `<= MAX_MITER_LIMIT_Q256`）。
    SetMiterLimit(u16),
    /// `OP_END_LAYER`。
    EndLayer,
}

/// 将设计坐标浮点数编码为有符号 Q8.8 `i16`；越界或非有限值返回 `None`。
#[must_use]
pub fn encode_q256_i16(v: f64) -> Option<i16> {
    if !v.is_finite() {
        return None;
    }
    let scaled = (v * f64::from(Q256_SCALE)).round();
    if scaled < f64::from(i16::MIN) || scaled > f64::from(i16::MAX) {
        return None;
    }
    Some(scaled as i16)
}

/// 将非负设计坐标浮点数编码为无符号 Q8.8 `u16`；负值、越界或非有限值返回 `None`。
#[must_use]
pub fn encode_q256_u16(v: f64) -> Option<u16> {
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    let scaled = (v * f64::from(Q256_SCALE)).round();
    if scaled > f64::from(u16::MAX) {
        return None;
    }
    Some(scaled as u16)
}

/// 将有符号 Q8.8 `i16` 还原为设计坐标 `f32`。
#[must_use]
#[inline]
pub const fn decode_q256_i16(v: i16) -> f32 {
    v as f32 / Q256_SCALE
}

/// 将无符号 Q8.8 `u16` 还原为设计坐标 `f32`。
#[must_use]
#[inline]
pub const fn decode_q256_u16(v: u16) -> f32 {
    v as f32 / Q256_SCALE
}

/// 零 panic、零 `unsafe`、零下标索引的字节码只读游标（严格基于 `split_at_checked`）。
#[derive(Clone, Copy, Debug)]
pub struct ByteCursor<'a> {
    rest: &'a [u8],
}

impl<'a> ByteCursor<'a> {
    /// 创建指向 `bytes` 起点的游标。
    #[must_use]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    /// 是否已到达字节码末尾。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    /// 剩余未读字节数。
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.rest.len()
    }

    /// 读取 `n` 字节；不足时返回 `None` 且不推进游标。
    #[must_use]
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.rest.split_at_checked(n)?;
        self.rest = tail;
        Some(head)
    }

    /// 读取 1 字节 `u8`。
    #[must_use]
    pub fn read_u8(&mut self) -> Option<u8> {
        let bytes = self.take(1)?;
        bytes.first().copied()
    }

    /// 读取小端 `u16`。
    #[must_use]
    pub fn read_u16_le(&mut self) -> Option<u16> {
        let bytes = self.take(2)?;
        let arr: [u8; 2] = bytes.try_into().ok()?;
        Some(u16::from_le_bytes(arr))
    }

    /// 读取小端 `i16`。
    #[must_use]
    pub fn read_i16_le(&mut self) -> Option<i16> {
        let bytes = self.take(2)?;
        let arr: [u8; 2] = bytes.try_into().ok()?;
        Some(i16::from_le_bytes(arr))
    }

    /// 读取 4 字节 RGBA 数组。
    #[must_use]
    pub fn read_rgba(&mut self) -> Option<[u8; 4]> {
        let bytes = self.take(4)?;
        bytes.try_into().ok()
    }

    /// 解码下一条操作码：
    /// - 到达末尾返回 `Ok(None)`；
    /// - 解码成功返回 `Ok(Some(op))`；
    /// - 遇到未知操作码、非法枚举或截断载荷返回 [`IconBytecodeError`]（fail-closed）。
    ///
    /// # Errors
    ///
    /// 字节码被截断、包含未知操作码或非法标志位时返回 [`IconBytecodeError`]。
    pub fn next_op(&mut self) -> Result<Option<DecodedIconOp>, IconBytecodeError> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        let op = self.read_u8().ok_or(IconBytecodeError::UnexpectedEof)?;
        let decoded = match op {
            OP_MOVE_TO => DecodedIconOp::MoveTo(
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_LINE_TO => DecodedIconOp::LineTo(
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_QUAD_TO => DecodedIconOp::QuadTo(
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_CUBIC_TO => DecodedIconOp::CubicTo(
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_CLOSE => DecodedIconOp::Close,
            OP_HLINE_TO => {
                DecodedIconOp::HLineTo(self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?)
            }
            OP_VLINE_TO => {
                DecodedIconOp::VLineTo(self.read_i16_le().ok_or(IconBytecodeError::UnexpectedEof)?)
            }
            OP_BEGIN_LAYER => {
                let flags = self.read_u8().ok_or(IconBytecodeError::UnexpectedEof)?;
                if (flags & !0x3F) != 0 {
                    return Err(IconBytecodeError::InvalidPayload);
                }
                DecodedIconOp::BeginLayer(flags)
            }
            OP_SET_FILL_RGBA => DecodedIconOp::SetFillRgba(
                self.read_rgba().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_SET_STROKE_RGBA => DecodedIconOp::SetStrokeRgba(
                self.read_rgba().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_SET_OPACITY => DecodedIconOp::SetOpacity(
                self.read_u8().ok_or(IconBytecodeError::UnexpectedEof)?,
                self.read_u8().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_SET_STROKE_WIDTH => DecodedIconOp::SetStrokeWidth(
                self.read_u16_le().ok_or(IconBytecodeError::UnexpectedEof)?,
            ),
            OP_SET_STROKE_STYLE => {
                let cap = IconCap::from_u8(self.read_u8().ok_or(IconBytecodeError::UnexpectedEof)?)
                    .ok_or(IconBytecodeError::InvalidPayload)?;
                let join =
                    IconJoin::from_u8(self.read_u8().ok_or(IconBytecodeError::UnexpectedEof)?)
                        .ok_or(IconBytecodeError::InvalidPayload)?;
                DecodedIconOp::SetStrokeStyle(cap, join)
            }
            OP_SET_MITER_LIMIT => {
                let raw = self.read_u16_le().ok_or(IconBytecodeError::UnexpectedEof)?;
                DecodedIconOp::SetMiterLimit(raw.min(MAX_MITER_LIMIT_Q256))
            }
            OP_END_LAYER => DecodedIconOp::EndLayer,
            other => return Err(IconBytecodeError::UnknownOpcode(other)),
        };
        Ok(Some(decoded))
    }
}

/// Q8.8 图标字节码增量编码器。
#[derive(Clone, Debug, Default)]
pub struct IconBytecodeEncoder {
    bytes: Vec<u8>,
}

impl IconBytecodeEncoder {
    /// 创建空编码器。
    #[must_use]
    pub const fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    /// 写入 `OP_MOVE_TO`。
    pub fn move_to(&mut self, x: i16, y: i16) {
        self.bytes.push(OP_MOVE_TO);
        self.bytes.extend_from_slice(&x.to_le_bytes());
        self.bytes.extend_from_slice(&y.to_le_bytes());
    }

    /// 写入 `OP_LINE_TO`（自动折叠为更紧凑的水平/垂直线段）。
    pub fn line_to(&mut self, cur_x: i16, cur_y: i16, x: i16, y: i16) {
        if y == cur_y && x != cur_x {
            self.bytes.push(OP_HLINE_TO);
            self.bytes.extend_from_slice(&x.to_le_bytes());
        } else if x == cur_x && y != cur_y {
            self.bytes.push(OP_VLINE_TO);
            self.bytes.extend_from_slice(&y.to_le_bytes());
        } else {
            self.bytes.push(OP_LINE_TO);
            self.bytes.extend_from_slice(&x.to_le_bytes());
            self.bytes.extend_from_slice(&y.to_le_bytes());
        }
    }

    /// 写入 `OP_QUAD_TO`。
    pub fn quad_to(&mut self, cx: i16, cy: i16, x: i16, y: i16) {
        self.bytes.push(OP_QUAD_TO);
        self.bytes.extend_from_slice(&cx.to_le_bytes());
        self.bytes.extend_from_slice(&cy.to_le_bytes());
        self.bytes.extend_from_slice(&x.to_le_bytes());
        self.bytes.extend_from_slice(&y.to_le_bytes());
    }

    /// 写入 `OP_CUBIC_TO`。
    pub fn cubic_to(&mut self, c1x: i16, c1y: i16, c2x: i16, c2y: i16, x: i16, y: i16) {
        self.bytes.push(OP_CUBIC_TO);
        self.bytes.extend_from_slice(&c1x.to_le_bytes());
        self.bytes.extend_from_slice(&c1y.to_le_bytes());
        self.bytes.extend_from_slice(&c2x.to_le_bytes());
        self.bytes.extend_from_slice(&c2y.to_le_bytes());
        self.bytes.extend_from_slice(&x.to_le_bytes());
        self.bytes.extend_from_slice(&y.to_le_bytes());
    }

    /// 写入 `OP_CLOSE`。
    pub fn close(&mut self) {
        self.bytes.push(OP_CLOSE);
    }

    /// 写入显式图层头及其非默认状态操作码。
    pub fn begin_layer(&mut self, paint: IconLayerPaint) {
        self.bytes.push(OP_BEGIN_LAYER);
        self.bytes.push(paint.to_flags_byte());
        if let Some(rgba) = paint.fill_rgba {
            self.bytes.push(OP_SET_FILL_RGBA);
            self.bytes.extend_from_slice(&rgba);
        }
        if let Some(rgba) = paint.stroke_rgba {
            self.bytes.push(OP_SET_STROKE_RGBA);
            self.bytes.extend_from_slice(&rgba);
        }
        if paint.fill_opacity != 255 || paint.stroke_opacity != 255 {
            self.bytes.push(OP_SET_OPACITY);
            self.bytes.push(paint.fill_opacity);
            self.bytes.push(paint.stroke_opacity);
        }
        if let Some(width_q256) = paint.stroke_width_q256 {
            self.bytes.push(OP_SET_STROKE_WIDTH);
            self.bytes.extend_from_slice(&width_q256.to_le_bytes());
        }
        if paint.cap != IconCap::Round || paint.join != IconJoin::Round {
            self.bytes.push(OP_SET_STROKE_STYLE);
            self.bytes.push(paint.cap as u8);
            self.bytes.push(paint.join as u8);
        }
        if paint.join == IconJoin::Miter && paint.miter_limit_q256 != MAX_MITER_LIMIT_Q256 {
            let clamped = paint.miter_limit_q256.min(MAX_MITER_LIMIT_Q256);
            self.bytes.push(OP_SET_MITER_LIMIT);
            self.bytes.extend_from_slice(&clamped.to_le_bytes());
        }
    }

    /// 写入 `OP_END_LAYER`。
    pub fn end_layer(&mut self) {
        self.bytes.push(OP_END_LAYER);
    }

    /// 消费编码器并输出字节码。
    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

#[derive(Clone, Copy)]
struct BoundsAcc {
    has_point: bool,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl BoundsAcc {
    fn new() -> Self {
        Self {
            has_point: false,
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    fn include(&mut self, x: f64, y: f64) {
        self.has_point = true;
        if x < self.min_x {
            self.min_x = x;
        }
        if y < self.min_y {
            self.min_y = y;
        }
        if x > self.max_x {
            self.max_x = x;
        }
        if y > self.max_y {
            self.max_y = y;
        }
    }
}

/// 解析字节码全部曲线并计算精确三次/二次贝塞尔极值几何包围盒 `[min_x, min_y, max_x, max_y]`（Q8.8）。
///
/// 字节码非法时返回 `None`；合法但无几何点时返回 `Some([0, 0, 0, 0])`。
#[must_use]
pub fn compute_bounds_q256(bytecode: &[u8]) -> Option<[i16; 4]> {
    let mut cursor = ByteCursor::new(bytecode);
    let mut acc = BoundsAcc::new();
    let mut cur = (0.0_f64, 0.0_f64);
    let mut subpath_start = (0.0_f64, 0.0_f64);
    let mut started = false;

    while let Some(op) = cursor.next_op().ok()? {
        match op {
            DecodedIconOp::MoveTo(x, y) => {
                let pt = (f64::from(x), f64::from(y));
                cur = pt;
                subpath_start = pt;
                started = true;
                acc.include(pt.0, pt.1);
            }
            DecodedIconOp::LineTo(x, y) if started => {
                let pt = (f64::from(x), f64::from(y));
                cur = pt;
                acc.include(pt.0, pt.1);
            }
            DecodedIconOp::HLineTo(x) if started => {
                cur.0 = f64::from(x);
                acc.include(cur.0, cur.1);
            }
            DecodedIconOp::VLineTo(y) if started => {
                cur.1 = f64::from(y);
                acc.include(cur.0, cur.1);
            }
            DecodedIconOp::QuadTo(cx, cy, x, y) if started => {
                let p0 = cur;
                let p1 = (f64::from(cx), f64::from(cy));
                let p2 = (f64::from(x), f64::from(y));
                acc.include(p2.0, p2.1);
                quad_extrema(p0.0, p1.0, p2.0, &mut acc.min_x, &mut acc.max_x);
                quad_extrema(p0.1, p1.1, p2.1, &mut acc.min_y, &mut acc.max_y);
                cur = p2;
            }
            DecodedIconOp::CubicTo(c1x, c1y, c2x, c2y, x, y) if started => {
                let p0 = cur;
                let p1 = (f64::from(c1x), f64::from(c1y));
                let p2 = (f64::from(c2x), f64::from(c2y));
                let p3 = (f64::from(x), f64::from(y));
                acc.include(p3.0, p3.1);
                cubic_extrema(p0.0, p1.0, p2.0, p3.0, &mut acc.min_x, &mut acc.max_x);
                cubic_extrema(p0.1, p1.1, p2.1, p3.1, &mut acc.min_y, &mut acc.max_y);
                cur = p3;
            }
            DecodedIconOp::Close if started => {
                cur = subpath_start;
            }
            DecodedIconOp::BeginLayer(_) | DecodedIconOp::EndLayer => {
                started = false;
            }
            _ => {}
        }
    }

    if !acc.has_point {
        return Some([0, 0, 0, 0]);
    }
    Some([
        acc.min_x
            .floor()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16,
        acc.min_y
            .floor()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16,
        acc.max_x
            .ceil()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16,
        acc.max_y
            .ceil()
            .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16,
    ])
}

fn quad_extrema(p0: f64, p1: f64, p2: f64, min_v: &mut f64, max_v: &mut f64) {
    let denom = p0 - 2.0 * p1 + p2;
    if denom.abs() > 1e-12 {
        let t = (p0 - p1) / denom;
        if t > 0.0 && t < 1.0 {
            let mt = 1.0 - t;
            let val = mt * mt * p0 + 2.0 * mt * t * p1 + t * t * p2;
            if val < *min_v {
                *min_v = val;
            }
            if val > *max_v {
                *max_v = val;
            }
        }
    }
}

fn cubic_extrema(p0: f64, p1: f64, p2: f64, p3: f64, min_v: &mut f64, max_v: &mut f64) {
    // B'(t) = 3*(a*t^2 + 2*b*t + c) where a = -p0 + 3p1 - 3p2 + p3, b = p0 - 2p1 + p2, c = p1 - p0
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = p0 - 2.0 * p1 + p2;
    let c = p1 - p0;
    let mut eval = |t: f64| {
        if t > 0.0 && t < 1.0 {
            let mt = 1.0 - t;
            let val =
                mt * mt * mt * p0 + 3.0 * mt * mt * t * p1 + 3.0 * mt * t * t * p2 + t * t * t * p3;
            if val < *min_v {
                *min_v = val;
            }
            if val > *max_v {
                *max_v = val;
            }
        }
    };
    if a.abs() <= 1e-12 {
        if b.abs() > 1e-12 {
            eval(-c / (2.0 * b));
        }
        return;
    }
    let disc = b * b - a * c;
    if disc >= 0.0 {
        let sqrt_disc = disc.sqrt();
        eval((-b + sqrt_disc) / a);
        eval((-b - sqrt_disc) / a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon::{IconFlags, IconGlyph, IconGlyphData, compute_icon_content_hash};

    #[test]
    fn truncated_bytecode_at_every_offset_fails_closed_without_panic() {
        let mut enc = IconBytecodeEncoder::new();
        enc.begin_layer(IconLayerPaint {
            fill: true,
            stroke: true,
            even_odd: true,
            fill_rgba: Some([10, 20, 30, 255]),
            stroke_rgba: Some([40, 50, 60, 200]),
            fill_opacity: 128,
            stroke_opacity: 200,
            stroke_width_q256: Some(384),
            cap: IconCap::Square,
            join: IconJoin::Miter,
            miter_limit_q256: 768,
        });
        enc.move_to(512, 512);
        enc.line_to(512, 512, 2048, 512);
        enc.line_to(2048, 512, 2048, 2048);
        enc.line_to(2048, 2048, 3072, 3072);
        enc.quad_to(3584, 2560, 4096, 3072);
        enc.cubic_to(4352, 3584, 4864, 3584, 5120, 3072);
        enc.close();
        enc.end_layer();
        let bytes = enc.finish();

        // 完整字节码必须成功解码并收集全部精确操作码边界
        assert!(compute_bounds_q256(&bytes).is_some());
        let mut op_boundaries = std::collections::BTreeSet::new();
        let mut full_cur = ByteCursor::new(&bytes);
        while full_cur.next_op().expect("valid full bytecode").is_some() {
            op_boundaries.insert(bytes.len() - full_cur.remaining());
        }
        assert!(op_boundaries.contains(&bytes.len()));

        // 每一个严格前缀截断：落在操作码边界应干净停止，落在半截载荷则必须 fail-closed 返回 Err(())，绝不 panic
        for prefix_len in 1..bytes.len() {
            let mut cur = ByteCursor::new(&bytes[..prefix_len]);
            let mut errored = false;
            loop {
                match cur.next_op() {
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        errored = true;
                        break;
                    }
                }
            }
            assert_eq!(
                errored,
                !op_boundaries.contains(&prefix_len),
                "prefix len {prefix_len} fail-closed mismatch (boundaries={op_boundaries:?})"
            );
        }

        // 显式验证未知操作码、非法枚举与半截载荷必定返回 Err(())
        assert!(ByteCursor::new(&[0xFF]).next_op().is_err());
        assert!(ByteCursor::new(&[OP_MOVE_TO, 1, 2, 3]).next_op().is_err());
        assert!(
            ByteCursor::new(&[OP_CUBIC_TO, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
                .next_op()
                .is_err()
        );
        assert!(
            ByteCursor::new(&[OP_SET_STROKE_STYLE, 9, 0])
                .next_op()
                .is_err()
        );
        assert!(ByteCursor::new(&[OP_BEGIN_LAYER, 0x80]).next_op().is_err());
        assert!(compute_bounds_q256(&[OP_QUAD_TO, 0, 0]).is_none());
    }

    #[test]
    fn cubic_extrema_bounds_capture_interior_bulge() {
        // 起点 (0, 0)，终点 (4, 0)，控制点 (0, 12) 与 (4, 12) -> 中点 t=0.5 处 y = 9.0
        let mut enc = IconBytecodeEncoder::new();
        enc.move_to(0, 0);
        enc.cubic_to(0, 12 * 256, 4 * 256, 12 * 256, 4 * 256, 0);
        let bytes = enc.finish();
        let bounds = compute_bounds_q256(&bytes).expect("valid cubic");
        assert_eq!(bounds, [0, 0, 4 * 256, 9 * 256]);
    }

    #[test]
    fn icon_glyph_equality_and_size_invariants() {
        const BC: &[u8] = &[OP_MOVE_TO, 0, 2, 0, 2, OP_CLOSE];
        const DATA_NAMED: IconGlyphData = IconGlyphData {
            content_hash: compute_icon_content_hash(
                BC,
                Some("demo"),
                6144,
                6144,
                512,
                IconFlags::HAS_STROKE,
                [512, 512, 512, 512],
            ),
            bytecode: BC,
            name: Some("demo"),
            viewbox_w_q256: 6144,
            viewbox_h_q256: 6144,
            default_stroke_q256: 512,
            flags: IconFlags::HAS_STROKE,
            bounds_q256: [512, 512, 512, 512],
        };
        const DATA_ANON: IconGlyphData = IconGlyphData {
            content_hash: compute_icon_content_hash(
                BC,
                None,
                6144,
                6144,
                512,
                IconFlags::HAS_STROKE,
                [512, 512, 512, 512],
            ),
            name: None,
            ..DATA_NAMED
        };
        assert_ne!(
            IconGlyph::new(&DATA_NAMED).content_hash(),
            IconGlyph::new(&DATA_ANON).content_hash()
        );
        assert_ne!(IconGlyph::new(&DATA_NAMED), IconGlyph::new(&DATA_ANON));
        assert_eq!(IconFlags::HAS_MITER.stroke_pad_factor(), 4.0);
        assert_eq!(IconFlags::HAS_SQUARE_CAP.stroke_pad_factor(), 1.5);
        assert_eq!(IconFlags::HAS_STROKE.stroke_pad_factor(), 1.0);
    }
}
