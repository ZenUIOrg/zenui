//! 行为层集成用例共享的命令目标与 host 辅助。
//!
//! 目标记录命令落地次数，用来断言“一次交互恰好一次激活”；host 用假时钟，
//! 用例不依赖宿主、窗口或 GPU。

use std::cell::Cell;
use std::rc::Rc;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, Command, CommandError, CommandTarget, FakeClock,
};
use zenui_behavior::pressable::{Pressable, PressableEvent};

/// 可比较的命令目标：记录每类命令的落地次数。
#[derive(Clone, Default)]
pub struct Probe {
    activations: Rc<Cell<u32>>,
    foci: Rc<Cell<u32>>,
    captures: Rc<Cell<u32>>,
    releases: Rc<Cell<u32>>,
}

impl Probe {
    /// 新的零计数目标。
    pub fn new() -> Self {
        Self::default()
    }

    /// 激活命令落地次数。
    pub fn activations(&self) -> u32 {
        self.activations.get()
    }

    /// 焦点命令落地次数。
    pub fn foci(&self) -> u32 {
        self.foci.get()
    }

    /// 捕获与释放命令落地次数。
    pub fn captures(&self) -> (u32, u32) {
        (self.captures.get(), self.releases.get())
    }
}

impl CommandTarget for Probe {
    fn activate(&self) -> Result<(), CommandError> {
        self.activations.set(self.activations.get() + 1);
        Ok(())
    }

    fn focus(&self) -> Result<(), CommandError> {
        self.foci.set(self.foci.get() + 1);
        Ok(())
    }

    fn capture_pointer(&self) -> Result<(), CommandError> {
        self.captures.set(self.captures.get() + 1);
        Ok(())
    }

    fn release_pointer(&self) -> Result<(), CommandError> {
        self.releases.set(self.releases.get() + 1);
        Ok(())
    }
}

/// 行为 host 与实例 key 的组合。
pub type Host = BehaviorHost<Command<Probe>, FakeClock>;
/// 可按下行为的实例 key。
pub type Key = BehaviorKey<Pressable<Probe>>;

/// 启动一个可按下实例。
pub fn start(host: &mut Host, target: Probe) -> Key {
    host.start(Pressable::new(target)).expect("start")
}

/// 派发事件并返回本趟产生的命令；stale key 让用例立即失败。
pub fn dispatch(host: &mut Host, key: &Key, event: PressableEvent) -> Vec<Command<Probe>> {
    let report = host.dispatch(key, event);
    assert!(!report.is_stale(), "pressable key is stale: {event:?}");
    report.into_commands()
}

/// 按产生顺序把命令交给目标执行。
pub fn apply(commands: Vec<Command<Probe>>) {
    for command in commands {
        command
            .apply()
            .expect("probe accepts every pressable command");
    }
}
