//! `<OverlayHost>` 组件挂载：宿主附着、懒挂载 `ToastHost` 与双槽交替 `AlertDialog`。
//!
//! 只使用公共组件与 runtime 能力（`AlertDialog`、`DialogController`、`ToastHost`、
//! `ToastQueue`、`Signal`、`show`、`MountCx::on_cleanup`），不绕过内部路径。

use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_macro::{component, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, mount_cx};
use zenui_view::{ChildrenFactory, show};

use crate::dialog::{AlertDialog, DialogController, DialogOpen, DialogOptions};
use crate::toast::ToastHost;

use super::registry::{HostSlots, OverlayHostDeadlineSource, OverlayRegistry};

/// 渲染 [`OverlayRegistry`] 中代码打开的 overlay（`confirm` 与 `toast`）的宿主组件。
///
/// 在应用或窗口根挂载一次；卸载时自动解除宿主附着，未完成的 `confirm` 立即以
/// `confirmed: false, reason: ChangeReason::Unmount` 结算并记录诊断。
/// `ToastHost` 在首次调用 [`OverlayRegistry::toast`] 时懒挂载；共享同一 [`OverlayRegistry`]
/// 的多宿主交接须位于同一 `Runtime` 内，跨 `Runtime` 并发挂载会在挂载期返回错误。
#[component(root = ::zenui_runtime)]
pub fn OverlayHost(registry: OverlayRegistry) -> MountResult<MountPlan> {
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let host_token = registry.allocate_host_token();
    let deadline =
        cx.register_deadline_source(OverlayHostDeadlineSource::new(registry.clone(), host_token))?;

    // 先原子登记宿主与清理钩子，再通知附着订阅者，最后按含回调结果的最新状态初始化
    // Signal；清理钩子登记后若后续创建失败，runtime 的 owner 清理会幂等地调用 `unmount_host`。
    let (shared_toast, attach_listeners) =
        registry.begin_host_mount(host_token, clock, deadline)?;
    let cleanup_registry = registry.clone();
    if let Err(err) = cx.on_cleanup(move || {
        cleanup_registry.unmount_host(host_token);
    }) {
        registry.unmount_host(host_token);
        return Err(err.into());
    }
    registry.notify_host_attached(attach_listeners);

    let (is_primary, init_toaster, init_a, init_b) = registry.initial_slot_flags_for(host_token);
    let toaster_mounted = cx.signal(init_toaster)?;
    let slot_a_open = cx.signal(init_a)?;
    let slot_b_open = cx.signal(init_b)?;
    let toast_signals = shared_toast.create_signals(&mut cx, is_primary)?;
    let toast_queue = shared_toast.queue_handle();

    registry.finish_host_mount(
        host_token,
        HostSlots {
            toaster_mounted,
            slot_a_open,
            slot_b_open,
            toast_signals,
        },
    );

    let toast_branch = ChildrenFactory::from(move || {
        let queue = toast_queue.clone();
        view! {
            root = ::zenui_runtime;
            <ToastHost controller={queue} />
        }
    });

    let confirm_a = confirm_slot_factory(registry.clone(), true);
    let confirm_b = confirm_slot_factory(registry, false);

    let root = crate::ui_element(
        "view",
        Vec::new(),
        &zenui_style::cascade::Sheet::EMPTY,
        Vec::new(),
        vec![
            show(toaster_mounted, toast_branch, None),
            show(slot_a_open, confirm_a, None),
            show(slot_b_open, confirm_b, None),
        ],
    );
    Ok(MountPlan::new(vec![root]))
}

fn confirm_slot_factory(registry: OverlayRegistry, even_slot: bool) -> ChildrenFactory {
    ChildrenFactory::from(move || {
        let Some(active) = registry.active_confirm_for_slot(even_slot) else {
            return Ok(MountPlan::new(Vec::new()));
        };
        let entry_id = active.entry_id;
        let mount_result = (|| -> MountResult<MountPlan> {
            let confirmed_flag = Rc::clone(&active.confirmed_flag);
            let settle_registry = registry.clone();
            let settle_flag = Rc::clone(&confirmed_flag);
            let controller = DialogController::new(
                DialogOptions::default()
                    .open(DialogOpen::Uncontrolled(true))
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        if !open {
                            settle_registry.settle_active_confirm(
                                entry_id,
                                settle_flag.get(),
                                details.reason(),
                                details.source(),
                            );
                        }
                    }),
            )?;
            let title = active.request.title().to_owned();
            let message = active.request.message().to_owned();
            let options = active.request.alert_options().clone();
            let on_confirm = crate::dialog::DialogActionHandler::new(move || {
                confirmed_flag.set(true);
            });
            view! {
                root = ::zenui_runtime;
                <AlertDialog
                    title={title}
                    message={message}
                    on_confirm={on_confirm}
                    controller={controller}
                    options={options}
                />
            }
        })();
        if mount_result.is_err() {
            registry.fail_active_confirm_mount(entry_id);
        }
        mount_result
    })
}
