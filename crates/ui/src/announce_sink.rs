//! 行为无关的运行期礼貌播报回调槽。
//!
//! 把 `Button` 的 1 秒延迟 `pending` 播报与 `AnnouncerHost`（`zenui-behavior/announce`）解耦：
//! - 未启用 `announcer` 特性时，`Button` 仍可通过本模块零依赖编译，`announce_polite_in`
//!   在未挂载宿主时静默返回 `false`；
//! - 启用并挂载 `AnnouncerHost` 时，宿主通过 [`register_active_announcer`] 登记按 `runtime_id`
//!   隔离的礼貌播报回调，并在卸载、回滚或 `Runtime` drop 时经 RAII 守卫精确注销。

#[cfg(feature = "announcer")]
use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

type PoliteAnnounceFn = Rc<dyn Fn(&str) -> bool>;
type AnnouncerEntry = (u64, PoliteAnnounceFn);
type AnnouncerRegistry = HashMap<u32, Vec<AnnouncerEntry>>;

thread_local! {
    static ACTIVE_ANNOUNCERS: RefCell<AnnouncerRegistry> = RefCell::new(HashMap::new());
}

#[cfg(feature = "announcer")]
thread_local! {
    static NEXT_ANNOUNCER_TOKEN: Cell<u64> = const { Cell::new(1) };
}

/// 活跃播报宿主的 RAII 注册守卫；析构时自动摘除回调并运行自定义清理。
#[cfg(feature = "announcer")]
pub(crate) struct ActiveAnnouncerGuard {
    runtime_id: u32,
    token: u64,
    on_drop: Option<Box<dyn FnOnce()>>,
}

#[cfg(feature = "announcer")]
impl Drop for ActiveAnnouncerGuard {
    fn drop(&mut self) {
        let _ = ACTIVE_ANNOUNCERS.try_with(|map| {
            if let Ok(mut map) = map.try_borrow_mut()
                && let Some(entries) = map.get_mut(&self.runtime_id)
            {
                entries.retain(|(entry_token, _)| *entry_token != self.token);
                if entries.is_empty() {
                    map.remove(&self.runtime_id);
                }
            }
        });
        if let Some(on_drop) = self.on_drop.take() {
            on_drop();
        }
    }
}

/// 为指定 `runtime_id` 登记一条活跃礼貌播报回调；析构守卫时注销并执行 `on_drop`。
#[cfg(feature = "announcer")]
pub(crate) fn register_active_announcer(
    runtime_id: u32,
    announce: impl Fn(&str) -> bool + 'static,
    on_drop: impl FnOnce() + 'static,
) -> ActiveAnnouncerGuard {
    let token = NEXT_ANNOUNCER_TOKEN.with(|next| {
        let id = next.get();
        next.set(id.wrapping_add(1));
        id
    });
    let callback: PoliteAnnounceFn = Rc::new(announce);
    ACTIVE_ANNOUNCERS.with(|map| {
        map.borrow_mut()
            .entry(runtime_id)
            .or_default()
            .push((token, callback));
    });
    ActiveAnnouncerGuard {
        runtime_id,
        token,
        on_drop: Some(Box::new(on_drop)),
    }
}

/// 向指定 `runtime_id` 内最近挂载的 `AnnouncerHost` 发起一次 polite 播报。
///
/// 未挂载宿主时静默返回 `false`，不强制要求调用方外包宿主。
#[allow(dead_code)]
pub(crate) fn announce_polite_in(runtime_id: u32, text: &str) -> bool {
    let callback = ACTIVE_ANNOUNCERS.with(|map| {
        map.borrow()
            .get(&runtime_id)
            .and_then(|entries| entries.last().map(|(_, cb)| Rc::clone(cb)))
    });
    callback.is_some_and(|cb| cb(text))
}

#[cfg(all(test, feature = "announcer"))]
pub(crate) fn has_active_announcer(runtime_id: u32) -> bool {
    ACTIVE_ANNOUNCERS.with(|map| map.borrow().contains_key(&runtime_id))
}
