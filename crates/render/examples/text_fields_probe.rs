//! 文本字段族的 headless 可见性探针：关系、值、密码掩码与字段状态。
//!
//! 运行：`cargo run -p zenui-render --example text_fields_probe --locked`。
//! 它只读取已提交快照与场景，不创建窗口或 GPU 资源；用于人工核对真实
//! 布局后的 Name/HelpText/Value/IsPassword/required/invalid 与错误区域。
//! gallery crate 交付后由 gallery 行取代。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::ui::behavior::locale::{Locale, LocaleProvider};
use zenui::ui::{
    Field, FieldContext, FieldOptions, NumberInput, NumberInputOptions, PasswordInput, TextField,
    TextFieldOptions, TextFieldValue, Textarea, TextareaOptions, TextareaValue,
};
use zenui_render::{ControlType, Scene, Viewport, accessibility};

fn probe(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    let search = signal(String::new());
    view! {
        <view class="flex flex-col gap-4">
            <TextField
                label="Email"
                value={TextFieldValue::Uncontrolled(String::from("a@b"))}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new()
                    .description("We never share it.")
                    .required(true)
                    .error("Enter an email address")
                    .on_submit(|| {})}
            />
            <PasswordInput
                label="Password"
                value={TextFieldValue::Uncontrolled(String::from("s3cret"))}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new().description("At least 8 characters.")}
            />
            <Textarea
                label="Notes"
                value={TextareaValue::Uncontrolled(String::from(
                    "first line\nsecond line\nthird line\nfourth line\nfifth line",
                ))}
                on_input={|_next: String| {}}
                options={TextareaOptions::new()
                    .rows(3)
                    .max_length(120)
                    .placeholder("Write a note")
                    .description("The textarea scrolls internally.")}
            />
            <NumberInput
                label="Quantity"
                value={1234.5}
                on_change={|_value: Option<f64>| {}}
                options={NumberInputOptions::new()
                    .min(0.0)
                    .max(10_000.0)
                    .step(0.5)
                    .locale(LocaleProvider::new(Locale::ArEg))}
            />
            <TextField
                label="Rejected"
                value={TextFieldValue::Uncontrolled(String::from("taken"))}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new()
                    .invalid(true)
                    .error("Already registered")}
            />
            <Field
                label="Search"
                options={FieldOptions::new()
                    .description("Press Enter to search.")
                    .required(true)
                    .filled(memo(move || !search.get().is_empty()))
                    .error("Enter a query")
                    .on_submit(|| {})}
                control={move |field: FieldContext| view! {
                    <text-input
                        ref={field.control()}
                        labelled-by={field.label()}
                        described-by={field.description()}
                        required={field.required()}
                        invalid={field.invalid()}
                        read-only={field.read_only()}
                        disabled={field.disabled()}
                        value={search}
                        on:input={move |next: String| search.set(next)}
                    />
                }}
            />
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| probe(None))
        .expect("mount the text field probe");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(520.0, 760.0, 1.0).expect("viewport");
    let scene = Scene::build(&snapshot, viewport).expect("scene");
    let tree = accessibility::build(&snapshot, &scene, "text-fields-probe", true);

    println!(
        "{:<10} {:<8} {:<16} {:<6} {:<7} {:<6} {:<5} help",
        "name", "type", "value", "req", "valid", "secret", "read"
    );
    // 标签文本节点与控件同名；按控制类型筛出编辑控件，避免把标签文本
    // 当成字段本身。
    for node in tree
        .iter()
        .filter(|node| node.control_type() == ControlType::Edit)
    {
        let name = node.name();
        let rect = node.rect();
        let value = node.value().unwrap_or("<none>");
        let valid = node.invalid().map(|invalid| !invalid).unwrap_or(true);
        println!(
            "{name:<10} {:<8?} {:<16} {:<6} {:<7} {:<6} {:<5} {} ({:.0},{:.0} {:.0}x{:.0})",
            node.control_type(),
            value,
            node.required(),
            valid,
            node.is_password(),
            node.is_read_only(),
            node.help_text().unwrap_or("<none>"),
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        );
    }

    println!("\n实时区域：");
    for node in tree.iter() {
        if let Some(region) = node.live_region() {
            println!(
                "  {region:?} {:?} {:?}",
                node.control_type(),
                node.live_text().unwrap_or("<none>")
            );
        }
    }
}
