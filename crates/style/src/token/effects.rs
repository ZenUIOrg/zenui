//! 阴影、动效与 z 层级 token。

use super::{ColorToken, TokenDescriptor, TokenId, UnknownToken};

/// 阴影 token；名称是 `shadow.<档位>`。
///
/// 几何以逻辑点表示；颜色来源是 [`ColorToken::Shadow`]，由主题解析成实际
/// RGBA 字节，alpha 参与合成。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShadowToken {
    /// `shadow.none`：无阴影。
    None,
    /// `shadow.sm`：贴地小阴影。
    Small,
    /// `shadow.md`：默认浮层阴影。
    Medium,
    /// `shadow.lg`：高层浮层阴影。
    Large,
}

impl ShadowToken {
    /// 按 canonical 名称查找阴影 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::Shadow(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::Shadow(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::Shadow)
    }
}

/// 阴影值：偏移、模糊、扩散与颜色来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShadowValue {
    offset_x: i32,
    offset_y: i32,
    blur: i32,
    spread: i32,
    color: ColorToken,
}

impl ShadowValue {
    /// 以逻辑点与颜色来源构造。
    pub const fn new(
        offset_x: i32,
        offset_y: i32,
        blur: i32,
        spread: i32,
        color: ColorToken,
    ) -> Self {
        Self {
            offset_x,
            offset_y,
            blur,
            spread,
            color,
        }
    }

    /// 水平偏移，逻辑点。
    pub const fn offset_x(self) -> i32 {
        self.offset_x
    }

    /// 垂直偏移，逻辑点。
    pub const fn offset_y(self) -> i32 {
        self.offset_y
    }

    /// 模糊半径，逻辑点。
    pub const fn blur(self) -> i32 {
        self.blur
    }

    /// 扩散半径，逻辑点。
    pub const fn spread(self) -> i32 {
        self.spread
    }

    /// 阴影颜色的来源 token。
    pub const fn color(self) -> ColorToken {
        self.color
    }
}

/// 动效时长 token；名称是 `motion.duration.<档位>`，值以毫秒表示。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MotionDurationToken {
    /// `motion.duration.instant`：0 毫秒。
    Instant,
    /// `motion.duration.fast`：100 毫秒。
    Fast,
    /// `motion.duration.normal`：200 毫秒。
    Normal,
    /// `motion.duration.slow`：300 毫秒。
    Slow,
}

impl MotionDurationToken {
    /// 按 canonical 名称查找时长 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::MotionDuration(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::MotionDuration(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::MotionDuration)
    }
}

/// 动效曲线 token；名称是 `motion.easing.<档位>`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MotionEasingToken {
    /// `motion.easing.standard`：两端都带缓入缓出。
    Standard,
    /// `motion.easing.decelerate`：进入时减速。
    Decelerate,
    /// `motion.easing.accelerate`：离开时加速。
    Accelerate,
}

impl MotionEasingToken {
    /// 按 canonical 名称查找曲线 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::MotionEasing(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::MotionEasing(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::MotionEasing)
    }
}

/// 三次贝塞尔缓动曲线；控制点以千分之一为单位的定点整数存储。
///
/// `(0, 0)` 是曲线起点，`(1000, 1000)` 是终点；两个 `x` 控制点声明在
/// 0 到 1000 之间，`y` 可以越界以表达回弹。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CubicBezier {
    x1: i16,
    y1: i16,
    x2: i16,
    y2: i16,
}

impl CubicBezier {
    /// 以千分比控制点构造。
    pub const fn new(x1: i16, y1: i16, x2: i16, y2: i16) -> Self {
        Self { x1, y1, x2, y2 }
    }

    /// 第一个控制点的 `x`，千分比。
    pub const fn x1(self) -> i16 {
        self.x1
    }

    /// 第一个控制点的 `y`，千分比。
    pub const fn y1(self) -> i16 {
        self.y1
    }

    /// 第二个控制点的 `x`，千分比。
    pub const fn x2(self) -> i16 {
        self.x2
    }

    /// 第二个控制点的 `y`，千分比。
    pub const fn y2(self) -> i16 {
        self.y2
    }

    /// 按输入进度求曲线上的输出进度。
    ///
    /// `progress` 是时间轴上的线性进度（0–1）；先解出参数 `t` 使曲线的 `x(t)`
    /// 等于该进度，再返回 `y(t)`。求值用固定迭代次数的二分，结果确定且不依赖
    /// 平台数学函数的精度差异；两个端点精确返回 0 与 1。
    pub fn sample(self, progress: f32) -> f32 {
        let x = f64::from(progress.clamp(0.0, 1.0));
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        let x1 = f64::from(self.x1) / 1_000.0;
        let y1 = f64::from(self.y1) / 1_000.0;
        let x2 = f64::from(self.x2) / 1_000.0;
        let y2 = f64::from(self.y2) / 1_000.0;
        // 控制点的 x 都在 [0, 1]，曲线在 x 上单调；二分 32 次把区间收敛到
        // 远小于一个像素对应的进度，固定次数保证结果可重复。
        let curve = |t: f64| {
            let inverse = 1.0 - t;
            3.0 * inverse * inverse * t * x1 + 3.0 * inverse * t * t * x2 + t * t * t
        };
        let mut low = 0.0_f64;
        let mut high = 1.0_f64;
        for _ in 0..32 {
            let middle = (low + high) / 2.0;
            if curve(middle) < x {
                low = middle;
            } else {
                high = middle;
            }
        }
        let t = (low + high) / 2.0;
        let inverse = 1.0 - t;
        let value = 3.0 * inverse * inverse * t * y1 + 3.0 * inverse * t * t * y2 + t * t * t;
        value as f32
    }
}

/// 层叠层级 token；名称是 `z.<层>`。
///
/// 数值只定义相对顺序，不规定渲染后端的最大层数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZLayerToken {
    /// `z.base`：0，文档流内容。
    Base,
    /// `z.raised`：10，卡片等抬升内容。
    Raised,
    /// `z.sticky`：20，吸顶或粘性元素。
    Sticky,
    /// `z.overlay`：30，overlay 层。
    Overlay,
    /// `z.modal`：40，模态对话框。
    Modal,
    /// `z.toast`：50，通知。
    Toast,
    /// `z.tooltip`：60，提示。
    Tooltip,
}

impl ZLayerToken {
    /// 按 canonical 名称查找层级 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::ZLayer(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::ZLayer(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::ZLayer)
    }
}
