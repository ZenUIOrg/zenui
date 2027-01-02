//! 导航与折叠组件共享的响应式读源包装。
//!
//! 组件内部的呈现状态只有两种来源：组件自己持有的 `Signal<bool>`（非受控
//! 行为提交的状态），或从父级 `Signal`/`Memo` 派生的 `Memo<bool>`（受控
//! 值与派生投影）。两者都要同时用于属性绑定、`Show` 条件与图标名称，因此
//! 统一成 [`BoolSource`]：属性绑定保留响应式身份，非受控镜像可以写回。

use zenui_runtime::{Memo, Read, Signal, memo};

/// 一个布尔呈现状态：非受控镜像或受控派生。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub(crate) enum BoolSource {
    /// 组件持有的镜像；行为提交后由适配器写回。
    Signal(Signal<bool>),
    /// 父级值派生的只读投影；组件不写外部值。
    Memo(Memo<bool>),
}

#[allow(dead_code)]
impl BoolSource {
    /// 非受控镜像。
    pub(crate) const fn signal(value: Signal<bool>) -> Self {
        Self::Signal(value)
    }

    /// 受控派生。
    pub(crate) const fn memo(value: Memo<bool>) -> Self {
        Self::Memo(value)
    }

    /// 属性与 `Show` 条件的类型化读源。
    pub(crate) fn read(self) -> Read<bool> {
        match self {
            Self::Signal(signal) => Read::from(signal),
            Self::Memo(memo) => Read::from(memo),
        }
    }

    /// 当前布尔值。
    pub(crate) fn get(self) -> bool {
        match self {
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
        }
    }

    /// 写回非受控镜像；受控投影不写外部值，因此是空操作。
    pub(crate) fn set(self, value: bool) {
        if let Self::Signal(signal) = self
            && signal.get() != value
        {
            signal.set(value);
        }
    }

    /// 按状态选择矢量图标句柄的读源。
    ///
    /// 图标句柄变化走类型化数据属性绑定，不需要重新挂载图标叶；方向性图标由字形
    /// 自身的 `RTL_MIRROR` 标记自动处理，这里只表达展开方向。
    pub(crate) fn icon_glyph(
        self,
        open: zenui_asset::IconGlyph,
        closed: zenui_asset::IconGlyph,
    ) -> Read<zenui_asset::IconGlyph> {
        Read::from(memo(move || if self.get() { open } else { closed }))
    }
}
