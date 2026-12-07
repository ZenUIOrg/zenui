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
use zenui_view::{ChildrenFactory, show, styled_element};

use crate::dialog::{AlertDialog, DialogController, DialogOpen, DialogOptions};
use crate::toast::{ToastHost, ToastQueue};

use super::registry::{HostBinding, OverlayRegistry};

/// 渲染 [`OverlayRegistry`] 中代码打开的 overlay（`confirm` 与 `toast`）的宿主组件。
///
/// 在应用或窗口根挂载一次；卸载时自动解除宿主附着，未完成的 `confirm` 立即以
/// `confirmed: false, reason: ChangeReason::Unmount` 结算并记录诊断。
/// `ToastHost` 在首次调用 [`OverlayRegistry::toast`] 时懒挂载。
#[component(root = ::zenui_runtime)]
pub fn OverlayHost(registry: OverlayRegistry) -> MountResult<MountPlan> {
    let mut cx = mount_cx()?;
    let (init_toaster, init_a, init_b) = registry.initial_slot_flags();
    let toaster_mounted = cx.signal(init_toaster)?;
    let slot_a_open = cx.signal(init_a)?;
    let slot_b_open = cx.signal(init_b)?;
    let toast_queue = ToastQueue::new(registry.toast_options())?;

    let guard = registry.attach_host();
    let host_token = registry.bind_host(HostBinding {
        toaster_mounted,
        slot_a_open,
        slot_b_open,
        toast_queue: toast_queue.clone(),
    });

    let cleanup_registry = registry.clone();
    cx.on_cleanup(move || {
        cleanup_registry.unbind_host(host_token);
        guard.detach();
    })?;

    let toast_branch = ChildrenFactory::from(move || {
        let queue = toast_queue.clone();
        view! {
            root = ::zenui_runtime;
            <ToastHost controller={queue} />
        }
    });

    let confirm_a = confirm_slot_factory(registry.clone(), true);
    let confirm_b = confirm_slot_factory(registry, false);

    let root = styled_element(
        "view",
        Vec::new(),
        &[],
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
    })
}
