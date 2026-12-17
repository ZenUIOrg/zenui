//! 表单页面：文本字段族、选择控件、字段组合、禁用/只读/无效与提交，以及
//! `Form`、`FilePicker` 与 `DropZone` 的静态组合行。

use zenui::prelude::*;
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::{
    Checkbox, CheckboxValue, DropZone, DropZoneController, DropZoneOptions, Field, FieldContext,
    FieldOptions, FilePicker, FilePickerController, FilePickerOptions, Form, FormController,
    FormOptions, NumberInput, NumberInputOptions, PasswordInput, RadioGroup, RadioGroupConfig,
    RadioItem, SearchInput, SearchInputOptions, Switch, TextField, TextFieldOptions,
    TextFieldValue, Textarea, TextareaOptions, TextareaValue, ToggleControlConfig,
};

/// 文本输入、搜索、选择控件、字段组合与表单提交。
#[component]
pub(crate) fn FormsPage() -> MountResult<MountPlan> {
    let email_label = element_ref();
    let email = signal(String::from("ada@example.com"));
    let search = signal(String::from("components"));
    let notes = signal(String::from("Deterministic layout notes."));
    let subscribe = signal(true);
    let wifi = signal(true);
    let size = signal(Some(1_usize));
    let field_query = signal(String::from("layout"));
    let submitted = signal(0_i32);

    // Form 组合：字段登记到控制器，提交/重置/取消由表单渲染；文件选择与
    // 拖放行只做静态呈现（gallery 页面没有窗口上下文，选择器报告
    // UnsupportedHost，拖放区域未绑定窗口处理器）。
    let account_form = FormController::new(
        FormOptions::new()
            .submit_label("Save account")
            .reset_label("Reset account")
            .cancel_label("Cancel account")
            .summary("Fix the highlighted fields")
            .on_submit(|_fields: &[String]| {}),
    )?;
    let account_name = account_form.field("name");
    let account_bio = account_form.field("bio");
    let account_name_value = signal(String::from("Ada Lovelace"));
    let account_bio_value = signal(String::from("Writes deterministic notes."));
    let attachment_picker = FilePickerController::new(
        FilePickerOptions::open_files()
            .titled("Choose attachments")
            .filter("Text files", ["txt", "md"]),
    )?;
    let import_zone = DropZoneController::new(
        DropZoneOptions::new()
            .accept_extensions(["txt", "md"])
            .on_drop(|_report: &zenui::ui::DropZoneReport| {}),
    )?;

    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Forms"</text>
            <text class="text-sm text-muted">
                "Fields cover labels, values, required, invalid, disabled, read-only, password, search and multiline; the Field composition owns label, description and error relations."
            </text>
            <view class="flex flex-col gap-1" style:width={once(px(360.0))}>
                <SearchInput
                    label="Search components"
                    value={TextFieldValue::Controlled(search)}
                    on_input={move |next: String| search.set(next)}
                    options={SearchInputOptions::new()
                        .placeholder("Search the gallery")
                        .access_key('f')
                        .on_search(move || submitted.set(submitted.get() + 1))}
                />
            </view>
            <view class="flex flex-col gap-2 p-3 bg-control rounded-md">
                <text class="text-sm font-medium">"Form composition"</text>
                <Form label="Account form" controller={account_form}>
                    <TextField
                        label="Account name"
                        value={TextFieldValue::Controlled(account_name_value)}
                        on_input={move |next: String| account_name_value.set(next)}
                        options={TextFieldOptions::new()
                            .required(true)
                            .description("Shown on your profile.")
                            .error("Enter an account name")
                            .form_field(account_name)}
                    />
                    <Textarea
                        label="Account bio"
                        value={TextareaValue::Controlled(account_bio_value)}
                        on_input={move |next: String| account_bio_value.set(next)}
                        options={TextareaOptions::new().rows(2).form_field(account_bio)}
                    />
                </Form>
            </view>
            <view class="flex flex-row gap-3 items-center">
                <FilePicker label="Choose attachments" controller={attachment_picker} />
                <view class="flex flex-col gap-1" style:width={once(px(320.0))}>
                    <DropZone
                        label="Drop files here"
                        description="Text and Markdown files."
                        controller={import_zone}
                    />
                </view>
            </view>
            <form
                class="flex flex-col gap-3"
                on:submit={move |_event: &mut SubmitEvent| submitted.set(submitted.get() + 1)}
            >
                <view class="flex flex-col gap-1">
                    <text ref={email_label} class="text-sm font-medium">"Email address"</text>
                    <text-input
                        label="Email"
                        labelled-by={email_label}
                        value={email}
                        placeholder="you@example.com"
                        required={true}
                        on:input={move |next: String| email.set(next)}
                    />
                </view>
                <view class="flex flex-col gap-1">
                    <TextField
                        label="Recovery email"
                        value={TextFieldValue::Uncontrolled(String::from("not-an-address"))}
                        on_input={|_next: String| {}}
                        options={TextFieldOptions::new()
                            .required(true)
                            .invalid(true)
                            .error("Enter a valid email address.")}
                    />
                </view>
                <view class="flex flex-row gap-4">
                    <view class="flex flex-col gap-1" style:width={once(px(280.0))}>
                        <Textarea
                            label="Notes"
                            value={notes}
                            on_input={move |next: String| notes.set(next)}
                            options={TextareaOptions::new()
                                .rows(3)
                                .max_length(120)
                                .placeholder("Write a note")
                                .description("Visible to reviewers.")}
                        />
                    </view>
                    <view class="flex flex-col gap-2">
                        <Checkbox
                            checked={subscribe}
                            label="Subscribe"
                            config={ToggleControlConfig::default()}
                            on_change={move |next: bool, _: ChangeDetails| subscribe.set(next)}
                        />
                        <Checkbox
                            checked={CheckboxValue::mixed()}
                            label="Indeterminate"
                            config={ToggleControlConfig::default()}
                            on_change={|_next: bool, _: ChangeDetails| {}}
                        />
                        <Checkbox
                            checked={true}
                            label="Disabled checked"
                            config={ToggleControlConfig::default().disabled(true)}
                            on_change={|_next: bool, _: ChangeDetails| {}}
                        />
                        <Switch
                            checked={wifi}
                            label="Wi-Fi"
                            config={ToggleControlConfig::default().access_key('w')}
                            on_change={move |next: bool, _: ChangeDetails| wifi.set(next)}
                        />
                        <Switch
                            checked={false}
                            label="Locked switch"
                            config={ToggleControlConfig::default().read_only(true)}
                            on_change={|_next: bool, _: ChangeDetails| {}}
                        />
                    </view>
                    <view class="flex flex-col gap-2">
                        <RadioGroup
                            items={vec![
                                RadioItem::new("Small"),
                                RadioItem::new("Medium"),
                                RadioItem::new("Large").disabled(true),
                            ]}
                            selected={size}
                            label="Size"
                            config={RadioGroupConfig::horizontal().description("Pick one")}
                            on_change={move |index: usize| size.set(Some(index))}
                        />
                        <text class="text-xs text-muted">"Read-only keeps focus and UIA selection."</text>
                    </view>
                </view>
                <view class="flex flex-row gap-3">
                    <view class="flex flex-col gap-1">
                        <PasswordInput
                            label="Password"
                            value={TextFieldValue::Uncontrolled(String::from("secret"))}
                            on_input={|_next: String| {}}
                            options={TextFieldOptions::new().description("At least 8 characters.")}
                        />
                    </view>
                    <view class="flex flex-col gap-1" style:width={once(px(160.0))}>
                        <NumberInput
                            label="Quantity"
                            value={Some(3.0_f64)}
                            on_change={|_next: Option<f64>| {}}
                            options={NumberInputOptions::new()
                                .min(0.0)
                                .max(99.0)
                                .step(1.0)}
                        />
                    </view>
                </view>
                <view class="flex flex-row gap-4 items-center">
                    <view class="flex flex-col gap-1" style:width={once(px(280.0))}>
                        <Field
                            label="Search"
                            options={FieldOptions::new()
                                .description("Filters the table below.")
                                .required(true)
                                .error("Enter a query")}
                            control={move |field: FieldContext| view! {
                                <text-input
                                    ref={field.control()}
                                    labelled-by={field.label()}
                                    described-by={field.description()}
                                    required={field.required()}
                                    invalid={field.invalid()}
                                    read-only={field.read_only()}
                                    disabled={field.disabled()}
                                    value={field_query}
                                    on:input={move |next: String| field_query.set(next)}
                                />
                            }}
                        />
                    </view>
                    <button
                        type="submit"
                        class="bg-accent text-inverse rounded-md px-4 py-2 font-semibold"
                        label="Save profile"
                    >"Save profile"</button>
                    <button class="bg-control rounded-md px-4 py-2" label="Cancel">"Cancel"</button>
                    <text class="text-xs text-muted">{move || format!("Submitted {} time(s)", submitted.get())}</text>
                </view>
            </form>
        </view>
    }
}
