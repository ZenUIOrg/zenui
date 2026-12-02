//! 行为初始化上下文：owner 作用域的 signal、元素引用与 cleanup。
//!
//! 组件在 setup 中把 [`MountCx`] 与注入时钟交给 [`BehaviorCx`]，再用它构造
//! 行为定义。这样行为拿到的本地 signal 与元素引用都登记在组件 owner 上：
//! 卸载时 runtime 按 owner 统一释放，内核不需要第二套资源登记表。

use std::marker::PhantomData;
use std::time::Duration;

use zenui_runtime::{CreationError, ElementRef, MountCx, Owner, ReactiveValue, Signal};

use super::clock::Clock;

/// 行为构造与初始化使用的 owner 作用域上下文。
///
/// 由挂载期的 [`MountCx`] 与一个注入时钟组成。signal 与元素引用随 owner
/// 释放；[`on_cleanup`](Self::on_cleanup) 在 owner 释放时运行一次。上下文
/// 只在构造期使用：行为过渡不接收它，也不在过渡中创建资源。
#[derive(Clone, Copy)]
pub struct BehaviorCx<'a> {
    mount: MountCx<'a>,
    clock: &'a dyn Clock,
    _not_send: PhantomData<*const ()>,
}

impl<'a> BehaviorCx<'a> {
    /// 组合挂载上下文与注入时钟。
    ///
    /// `'a` 取两者的较短借用；`MountCx` 可以收缩到更短的 owner 作用域，
    /// 因此组件内的本地时钟也可以作为注入来源。
    pub fn new(mount: &MountCx<'a>, clock: &'a dyn Clock) -> Self {
        Self {
            mount: *mount,
            clock,
            _not_send: PhantomData,
        }
    }

    /// 当前组件的 owner；行为把资源登记在它上面。
    pub fn owner(&self) -> Owner {
        self.mount.owner()
    }

    /// 注入时钟的当前读数。
    pub fn now(&self) -> Duration {
        self.clock.now()
    }

    /// 注入时钟本身；行为构造可以保存它用于初始化计算。
    pub fn clock(&self) -> &'a dyn Clock {
        self.clock
    }

    /// 在 owner 上创建本地 signal。
    ///
    /// # Errors
    ///
    /// 没有安装 runtime、owner 已释放或当前阶段禁止创建时返回
    /// [`CreationError`]。
    pub fn signal<T: ReactiveValue>(&self, value: T) -> Result<Signal<T>, CreationError> {
        self.mount.signal(value)
    }

    /// 在 owner 上创建元素引用。
    ///
    /// # Errors
    ///
    /// 规则与 [`BehaviorCx::signal`] 相同。
    pub fn element_ref(&self) -> Result<ElementRef, CreationError> {
        self.mount.element_ref()
    }

    /// 在 owner 上登记清理回调；owner 释放时按注册逆序运行。
    ///
    /// # Errors
    ///
    /// runtime 不可用、owner 已释放或处于 cleanup 阶段时返回
    /// [`CreationError`]。
    pub fn on_cleanup(&self, cleanup: impl FnOnce() + 'static) -> Result<(), CreationError> {
        let mut mount = self.mount;
        mount.on_cleanup(cleanup)
    }
}

impl std::fmt::Debug for BehaviorCx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BehaviorCx")
            .field("owner", &self.mount.owner())
            .finish_non_exhaustive()
    }
}
