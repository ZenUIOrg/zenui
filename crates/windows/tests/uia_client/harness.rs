//! 进程内 UIA client harness：隐藏宿主、STA 客户端、树/属性/pattern 与事件订阅。
//!
//! 宿主在独立线程上运行消息泵，客户端在测试线程的 STA 上通过系统
//! `IUIAutomation` 读取 provider 发布的树。所有等待都有上限；失败时打印
//! 客户端可见的树，便于区分 provider 没有发布与断言看错节点。
//!
//! 事件回调可能由 UIA 核心在任意线程调用，因此记录器只用 `Arc<Mutex<_>>`
//! 保存事件，并在跨 FFI 边界前吞掉 panic。

use std::any::Any;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::{
    OleInitialize, OleUninitialize, SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound,
    SafeArrayGetUBound,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_I4, VT_R8};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationEventHandler,
    IUIAutomationEventHandler_Impl, IUIAutomationFocusChangedEventHandler,
    IUIAutomationFocusChangedEventHandler_Impl, IUIAutomationPropertyChangedEventHandler,
    IUIAutomationPropertyChangedEventHandler_Impl, IUIAutomationStructureChangedEventHandler,
    IUIAutomationStructureChangedEventHandler_Impl, IUIAutomationTreeWalker, TreeScope_Descendants,
    TreeScope_Subtree, UIA_AutomationIdPropertyId, UIA_ControlTypePropertyId, UIA_EVENT_ID,
    UIA_NamePropertyId, UIA_PATTERN_ID, UIA_PROPERTY_ID,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClientRect, MSG, PM_REMOVE, PeekMessageW, PostThreadMessageW,
    TranslateMessage, WM_QUIT,
};
use windows::core::{BSTR, Interface, Ref, Result as WinResult, implement};
use zenui_runtime::Runtime;
use zenui_windows::{Host, HostConfig};

/// harness 窗口统一使用的目录键。
pub const MAIN: &str = "main";
/// 首帧、GPU 与 COM 初始化的预算；CI 的软件适配器更慢。
const SETUP_TIMEOUT: Duration = Duration::from_secs(30);
/// 单条断言等待树或事件的上限；超时是失败而不是挂起。
///
/// UIA 核心在 CI 的负载下会把选择与属性事件异步排入客户端套间的消息队列，
/// 8 秒预算在 `IsSelected` 这类多事件断言上会误报（本机与部分 CI 运行能通过）。
/// 30 秒仍是有界等待：事件缺失依旧以失败和树诊断结束，断言与重复折叠语义不变。
const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
/// 反向事件断言的静默窗口：后台窗口不得在这段时间内投递聚焦事件。
pub const QUIET_WINDOW: Duration = Duration::from_millis(500);

static SERIAL: Mutex<()> = Mutex::new(());

/// 同一进程内的 UIA 用例共享显示与合成资源；即使调用方忘了
/// `--test-threads=1`，这个锁也让它们一次只运行一个。
pub fn serial_guard() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poison| poison.into_inner())
}

struct HostSession {
    hwnd: HWND,
    thread_id: u32,
    join: Option<JoinHandle<()>>,
    failure: Arc<Mutex<Option<String>>>,
}

impl HostSession {
    fn open<F>(setup: F) -> Self
    where
        F: FnOnce(&mut Runtime) + Send + 'static,
    {
        let (start_tx, start_rx) = mpsc::channel::<Result<(isize, u32), String>>();
        let failure = Arc::new(Mutex::new(None));
        let failure_in = Arc::clone(&failure);
        let join = std::thread::spawn(move || {
            let mut runtime = Runtime::new();
            let startup = catch_unwind(AssertUnwindSafe(|| {
                setup(&mut runtime);
                let mut host =
                    Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
                host.pump().expect("process the first frame");
                let hwnd = host.hwnd(MAIN).expect("the primary window exists");
                (host, hwnd)
            }));
            match startup {
                Ok((mut host, hwnd)) => {
                    // 真实的宿主消息循环在整个运行期间安装宿主指针。`pump()`
                    // 只在调用期间安装，间隙里到达的同步 `WM_GETOBJECT` 会落到
                    // `DefWindowProc`，让 UIA 只看到没有片段子树的宿主窗口。
                    let thread_id = unsafe { GetCurrentThreadId() };
                    let _ = start_tx.send(Ok((hwnd.0 as isize, thread_id)));
                    if let Err(error) = host.run() {
                        *failure_in
                            .lock()
                            .unwrap_or_else(|poison| poison.into_inner()) =
                            Some(format!("the host run loop failed: {error}"));
                    }
                }
                Err(payload) => {
                    let _ = start_tx.send(Err(panic_message(payload)));
                }
            }
        });
        match start_rx.recv_timeout(SETUP_TIMEOUT) {
            Ok(Ok((raw, thread_id))) => Self {
                hwnd: HWND(raw as *mut c_void),
                thread_id,
                join: Some(join),
                failure,
            },
            Ok(Err(message)) => {
                let _ = join.join();
                panic!("the host thread failed during setup: {message}");
            }
            Err(error) => {
                // 初始化线程卡在原生调用里时不要 join：让测试失败，线程随进程退出。
                panic!(
                    "the host did not publish its first frame within {SETUP_TIMEOUT:?}: {error}"
                );
            }
        }
    }

    fn failure(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }
}

impl Drop for HostSession {
    fn drop(&mut self) {
        // 安全：线程标识由该线程自己报告；WM_QUIT 只结束它的 GetMessage 循环，
        // Host 在线程结束时随栈帧释放。
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct UiaClient {
    automation: Option<IUIAutomation>,
}

impl UiaClient {
    fn new() -> Self {
        // UIA 客户端要求 STA；与隐藏宿主的内嵌 provider 在同一进程内通过
        // COM 协议交互，不启动第二个进程。
        unsafe { OleInitialize(None) }.expect("initialize OLE for the UIA client");
        let automation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("create the UIA client");
        Self {
            automation: Some(automation),
        }
    }

    fn automation(&self) -> &IUIAutomation {
        self.automation.as_ref().expect("the UIA client is alive")
    }
}

impl Drop for UiaClient {
    fn drop(&mut self) {
        // 先撤销本客户端注册的事件处理器，再释放 COM 对象，最后成对释放套间；
        // host 线程可能仍在投递事件，撤销之后回调不会再进入测试代码。
        if let Some(automation) = self.automation.take() {
            unsafe {
                let _ = automation.RemoveAllEventHandlers();
            }
            drop(automation);
        }
        unsafe { OleUninitialize() };
    }
}

/// 一个隐藏宿主窗口与它的 UIA 客户端视图。
///
/// 字段顺序就是释放顺序：客户端、宿主。事件处理器在客户端释放时撤销，
/// 因此宿主停泵前不会再有回调进入已释放的测试状态。
pub struct UiaHarness {
    client: Option<UiaClient>,
    session: Option<HostSession>,
}

impl UiaHarness {
    /// 启动隐藏宿主并把它发布给 UIA。`setup` 负责声明并显示 `main` 窗口。
    pub fn open<F>(setup: F) -> Self
    where
        F: FnOnce(&mut Runtime) + Send + 'static,
    {
        let session = HostSession::open(setup);
        let client = UiaClient::new();
        // 先解析一次根：首次 WM_GETOBJECT 触发宿主的 provider 与树发布路径；
        // 后续查询每次重新解析。
        let _ = unsafe { client.automation().ElementFromHandle(session.hwnd) }
            .expect("UIA resolves the published window");
        Self {
            client: Some(client),
            session: Some(session),
        }
    }

    pub fn host_failure(&self) -> Option<String> {
        self.session.as_ref().and_then(HostSession::failure)
    }

    pub fn hwnd(&self) -> HWND {
        self.session
            .as_ref()
            .expect("the host session is alive")
            .hwnd
    }

    pub fn automation(&self) -> &IUIAutomation {
        self.client
            .as_ref()
            .expect("the UIA client is alive")
            .automation()
    }

    /// 当前窗口根元素。
    ///
    /// 结构变化后 UIA 核心可能让更早解析的根元素只暴露宿主原生子树；客户端
    /// 的可靠做法是重新从 HWND 解析根，再沿新根读取。这里每次查询都重新
    /// 解析，避免把核心的元素缓存当成 provider 树。
    pub fn root(&self) -> IUIAutomationElement {
        // 安全：ElementFromHandle 只读取已发布窗口的辅助功能根；隐藏窗口
        // 仍需消息循环应答，宿主线程已经在运行它。
        unsafe { self.automation().ElementFromHandle(self.hwnd()) }
            .expect("resolve the window root element")
    }

    /// 按 UIA `Name` 条件查找后代；条件由客户端构造，由 provider 属性应答。
    pub fn try_find_named(&self, name: &str) -> Option<IUIAutomationElement> {
        let value = bstr_variant(name);
        let condition = unsafe {
            self.automation()
                .CreatePropertyCondition(UIA_NamePropertyId, &value)
        }
        .expect("create the Name condition");
        self.first_descendant(&condition)
    }

    pub fn find_named(&self, name: &str) -> IUIAutomationElement {
        self.try_find_named(name).unwrap_or_else(|| {
            panic!(
                "the UIA client finds a descendant named {name:?} (host failure: {:?})\n{}",
                self.host_failure(),
                self.dump_tree()
            )
        })
    }

    /// 按 `AutomationId` 条件查找后代。
    pub fn try_find_by_automation_id(&self, id: &str) -> Option<IUIAutomationElement> {
        let value = bstr_variant(id);
        let condition = unsafe {
            self.automation()
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &value)
        }
        .expect("create the AutomationId condition");
        self.first_descendant(&condition)
    }

    pub fn find_by_automation_id(&self, id: &str) -> IUIAutomationElement {
        self.try_find_by_automation_id(id).unwrap_or_else(|| {
            panic!(
                "the UIA client finds a descendant with AutomationId {id:?} (host failure: {:?})\n{}",
                self.host_failure(),
                self.dump_tree()
            )
        })
    }

    /// 按控制类型条件返回全部后代；用于证明条件查询与树内容一致。
    pub fn find_all_control_type(&self, control_type: i32) -> Vec<IUIAutomationElement> {
        let value = i32_variant(control_type);
        let condition = unsafe {
            self.automation()
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &value)
        }
        .expect("create the ControlType condition");
        self.descendants_with(&condition)
    }

    /// 全部后代元素；只用于诊断与粗粒度结构断言。
    pub fn descendants(&self) -> Vec<IUIAutomationElement> {
        let condition =
            unsafe { self.automation().CreateTrueCondition() }.expect("create the true condition");
        self.descendants_with(&condition)
    }

    fn descendants_with(
        &self,
        condition: &windows::Win32::UI::Accessibility::IUIAutomationCondition,
    ) -> Vec<IUIAutomationElement> {
        let root = self.root();
        let elements = unsafe { root.FindAll(TreeScope_Descendants, condition) }
            .expect("query the descendant elements");
        let length = unsafe { elements.Length() }.expect("element count");
        (0..length)
            .map(|index| unsafe { elements.GetElement(index) }.expect("element"))
            .collect()
    }

    fn first_descendant(
        &self,
        condition: &windows::Win32::UI::Accessibility::IUIAutomationCondition,
    ) -> Option<IUIAutomationElement> {
        let root = self.root();
        first_descendant_of(&root, condition)
    }

    /// 在片段锚点内按名称查找；结构变化后继续使用同一个片段元素。
    ///
    /// 进程内客户端在结构变化后可能让 HWND 根元素退回宿主原生子树；
    /// 已解析的片段元素仍解析当前发布树，因此结构相关用例从内容锚点读取。
    pub fn try_find_named_within(
        &self,
        anchor: &IUIAutomationElement,
        name: &str,
    ) -> Option<IUIAutomationElement> {
        let value = bstr_variant(name);
        let condition = unsafe {
            self.automation()
                .CreatePropertyCondition(UIA_NamePropertyId, &value)
        }
        .expect("create the Name condition");
        first_descendant_of(anchor, &condition)
    }

    pub fn find_named_within(
        &self,
        anchor: &IUIAutomationElement,
        name: &str,
    ) -> IUIAutomationElement {
        self.try_find_named_within(anchor, name).unwrap_or_else(|| {
            panic!(
                "the UIA client finds a descendant named {name:?} (host failure: {:?})\n{}",
                self.host_failure(),
                self.dump_tree()
            )
        })
    }

    /// 泵客户端消息并等待条件成立；事件的 STA 投递需要这个循环。
    pub fn wait(&self, what: &str, mut settled: impl FnMut() -> bool) {
        let deadline = Instant::now() + SETTLE_TIMEOUT;
        loop {
            pump_client_messages();
            if let Some(failure) = self.session.as_ref().and_then(HostSession::failure) {
                panic!("{what}: {failure}\n{}", self.dump_tree());
            }
            if settled() {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "{what} did not settle within {SETTLE_TIMEOUT:?}\n{}",
                    self.dump_tree()
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// 带事件记录的等待；超时时把已记录的原始事件一并打印，便于区分 OS 的
    /// 重复投递与 provider 的重发。
    pub fn wait_with_events(&self, what: &str, log: &EventLog, mut settled: impl FnMut() -> bool) {
        let deadline = Instant::now() + SETTLE_TIMEOUT;
        loop {
            pump_client_messages();
            if let Some(failure) = self.session.as_ref().and_then(HostSession::failure) {
                panic!(
                    "{what}: {failure}\n{}\nrecorded events: {:?}",
                    self.dump_tree(),
                    log.snapshot()
                );
            }
            if settled() {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "{what} did not settle within {SETTLE_TIMEOUT:?}\n{}\nrecorded events: {:?}",
                    self.dump_tree(),
                    log.snapshot()
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// 只泵消息，不改变状态；反向断言用它证明“没有发生”。
    pub fn quiet(&self, duration: Duration) {
        let deadline = Instant::now() + duration;
        loop {
            pump_client_messages();
            if let Some(failure) = self.session.as_ref().and_then(HostSession::failure) {
                panic!(
                    "the host failed while observing a quiet window: {failure}\n{}",
                    self.dump_tree()
                );
            }
            if Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// 失败诊断：从根按 Raw View 遍历当前发布树。
    pub fn dump_tree(&self) -> String {
        let mut out = String::from("UIA tree at failure:\n");
        let root = self.root();
        match unsafe { self.automation().RawViewWalker() } {
            Ok(walker) => dump_walker(&walker, &root, 0, &mut out),
            Err(_) => out.push_str("  (the raw view walker is unavailable)\n"),
        }
        out
    }

    /// 订阅一个 automation 事件（选择、窗口、菜单、tooltip、live region 等）。
    ///
    /// 作用域以窗口的片段内容根或目标元素为锚点，不用 HWND 根元素：进程内
    /// 客户端在 HWND 根上注册后，第一次结构变化会让核心的根解析退回宿主
    /// 原生子树。锚定到片段后，事件集合仍由 provider 的同一棵发布树决定。
    pub fn add_automation_handler(
        &self,
        event_id: UIA_EVENT_ID,
        element: &IUIAutomationElement,
        log: Arc<EventLog>,
    ) {
        let handler: IUIAutomationEventHandler = AutomationEventRecorder { log }.into();
        unsafe {
            self.automation().AddAutomationEventHandler(
                event_id,
                element,
                TreeScope_Subtree,
                None,
                &handler,
            )
        }
        .expect("subscribe to the automation event");
    }

    /// 订阅属性变化；只接收列出的属性，避免无关噪声。
    pub fn add_property_handler(
        &self,
        element: &IUIAutomationElement,
        properties: &[UIA_PROPERTY_ID],
        log: Arc<EventLog>,
    ) {
        let handler: IUIAutomationPropertyChangedEventHandler =
            PropertyEventRecorder { log }.into();
        unsafe {
            self.automation().AddPropertyChangedEventHandlerNativeArray(
                element,
                TreeScope_Subtree,
                None,
                &handler,
                properties,
            )
        }
        .expect("subscribe to the property events");
    }

    /// 订阅指定片段元素子树的结构变化。
    pub fn add_structure_handler(&self, element: &IUIAutomationElement, log: Arc<EventLog>) {
        let handler: IUIAutomationStructureChangedEventHandler =
            StructureEventRecorder { log }.into();
        unsafe {
            self.automation().AddStructureChangedEventHandler(
                element,
                TreeScope_Subtree,
                None,
                &handler,
            )
        }
        .expect("subscribe to the structure events");
    }

    /// 窗口片段内容的锚点：已知控件沿 Raw View 向上的父容器。
    ///
    /// 测试通常已经按名称找到一个稳定控件；它的父容器就是注册子树事件的
    /// 片段根，不需要再从 HWND 根猜测哪一枝是宿主 chrome。
    pub fn content_root_of(&self, element: &IUIAutomationElement) -> IUIAutomationElement {
        let walker = unsafe { self.automation().RawViewWalker() }.expect("the raw view walker");
        unsafe { walker.GetParentElement(element) }.expect("the element has a parent")
    }

    /// 订阅全局聚焦事件；回调按进程号过滤，只记录本进程的窗口。
    pub fn add_focus_handler(&self, log: Arc<EventLog>) {
        let handler: IUIAutomationFocusChangedEventHandler = FocusEventRecorder {
            log,
            process_id: std::process::id(),
        }
        .into();
        unsafe {
            self.automation()
                .AddFocusChangedEventHandler(None, &handler)
        }
        .expect("subscribe to the focus events");
    }
}

impl Drop for UiaHarness {
    fn drop(&mut self) {
        self.client.take();
        self.session.take();
    }
}

fn first_descendant_of(
    element: &IUIAutomationElement,
    condition: &windows::Win32::UI::Accessibility::IUIAutomationCondition,
) -> Option<IUIAutomationElement> {
    let elements = unsafe { element.FindAll(TreeScope_Descendants, condition) }
        .expect("query the descendant elements");
    let length = unsafe { elements.Length() }.expect("element count");
    (length > 0).then(|| unsafe { elements.GetElement(0) }.expect("element"))
}

fn pump_client_messages() {
    let mut message = MSG::default();
    // 安全：MSG 是本地输出缓冲；客户端 STA 没有自己的窗口，这里只派发
    // COM/UIA 投递到套间的消息。
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn dump_walker(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    out: &mut String,
) {
    if depth > 16 {
        out.push_str("  ...\n");
        return;
    }
    let name = unsafe { element.CurrentName() }
        .map(|value| value.to_string())
        .unwrap_or_default();
    let control_type = unsafe { element.CurrentControlType() }
        .map(|value| value.0)
        .unwrap_or(-1);
    let automation_id = unsafe { element.CurrentAutomationId() }
        .map(|value| value.to_string())
        .unwrap_or_default();
    out.push_str(&format!(
        "{}- {name:?} control={control_type} automation_id={automation_id:?}\n",
        "  ".repeat(depth)
    ));
    let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
    while let Some(current) = child {
        dump_walker(walker, &current, depth + 1, out);
        child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
    }
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        String::from("unknown panic payload")
    }
}

/// 客户端读到的当前名称；失败视为空字符串，便于诊断输出。
pub fn name(element: &IUIAutomationElement) -> String {
    unsafe { element.CurrentName() }
        .map(|value| value.to_string())
        .unwrap_or_default()
}

pub fn control_type(element: &IUIAutomationElement) -> i32 {
    unsafe { element.CurrentControlType() }
        .expect("read the ControlType property")
        .0
}

pub fn automation_id(element: &IUIAutomationElement) -> String {
    unsafe { element.CurrentAutomationId() }
        .map(|value| value.to_string())
        .unwrap_or_default()
}

/// 元素的物理屏幕边界；provider 返回 f64，客户端的 `RECT` 取整。
pub fn current_rect(element: &IUIAutomationElement) -> RECT {
    unsafe { element.CurrentBoundingRectangle() }.expect("read the BoundingRectangle property")
}

pub fn current_is_enabled(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsEnabled() }
        .expect("read the IsEnabled property")
        .as_bool()
}

pub fn current_is_offscreen(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsOffscreen() }
        .expect("read the IsOffscreen property")
        .as_bool()
}

pub fn current_is_keyboard_focusable(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsKeyboardFocusable() }
        .expect("read the IsKeyboardFocusable property")
        .as_bool()
}

/// 原生客户区尺寸与屏幕原点；用于证明根边界来自窗口客户区。
pub fn native_client_rect(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut client = RECT::default();
    unsafe { GetClientRect(hwnd, &mut client) }.expect("read the native client rect");
    let mut origin = POINT { x: 0, y: 0 };
    assert!(
        unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool(),
        "translate the native client origin"
    );
    (origin.x, origin.y, client.right, client.bottom)
}

pub fn bstr_property(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> String {
    let variant = unsafe { element.GetCurrentPropertyValue(id) }.expect("text property");
    // 安全：provider 把文本属性返回为 VT_BSTR，由这个 VARIANT 持有。
    unsafe { &variant.Anonymous.Anonymous.Anonymous.bstrVal }.to_string()
}

pub fn bool_property(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> bool {
    let variant = unsafe { element.GetCurrentPropertyValue(id) }.expect("boolean property");
    // 安全：provider 把布尔属性返回为 VT_BOOL。
    unsafe { variant.Anonymous.Anonymous.Anonymous.boolVal }.0 != 0
}

pub fn i32_property(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> i32 {
    let variant = unsafe { element.GetCurrentPropertyValue(id) }.expect("integer property");
    // 安全：provider 把整数属性返回为 VT_I4。
    unsafe { variant.Anonymous.Anonymous.Anonymous.lVal }
}

/// 取回客户端 pattern 接口；缺失 pattern 返回 `UIA_E_ELEMENTNOTAVAILABLE`
/// 或空结果，调用方按失败处理，不伪造 provider。
pub fn pattern<T: Interface>(
    element: &IUIAutomationElement,
    pattern_id: UIA_PATTERN_ID,
) -> WinResult<T> {
    unsafe { element.GetCurrentPatternAs::<T>(pattern_id) }
}

/// provider 本地 runtime ID（`UiaAppendRuntimeId` + 节点 ID）；根返回空。
pub fn runtime_id(element: &IUIAutomationElement) -> Vec<i32> {
    let array = unsafe { element.GetRuntimeId() }.expect("read the runtime id");
    if array.is_null() {
        return Vec::new();
    }
    let lower = unsafe { SafeArrayGetLBound(array, 1) }.expect("lower runtime id bound");
    let upper = unsafe { SafeArrayGetUBound(array, 1) }.expect("upper runtime id bound");
    let mut ids = Vec::new();
    for index in lower..=upper {
        let mut value = 0i32;
        // 安全：value 是本地输出缓冲；索引由数组边界确定。
        unsafe { SafeArrayGetElement(array, &index, (&mut value as *mut i32).cast()) }
            .expect("runtime id element");
        ids.push(value);
    }
    let _ = unsafe { SafeArrayDestroy(array) };
    ids
}

fn bstr_variant(value: &str) -> VARIANT {
    use std::mem::ManuallyDrop;
    use windows::Win32::System::Variant::{VARIANT_0, VARIANT_0_0, VARIANT_0_0_0};
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BSTR,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 {
                    bstrVal: ManuallyDrop::new(BSTR::from(value)),
                },
            }),
        },
    }
}

fn i32_variant(value: i32) -> VARIANT {
    use std::mem::ManuallyDrop;
    use windows::Win32::System::Variant::{VARIANT_0, VARIANT_0_0, VARIANT_0_0_0};
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_I4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { lVal: value },
            }),
        },
    }
}

/// 一条客户端观察到的事件；只保留断言需要的字段。
#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    Automation(i32),
    Property(i32, EventValue),
    Structure(i32),
    Focus,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventValue {
    Bool(bool),
    Integer(i32),
    Text(String),
    Real(f64),
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedEvent {
    pub kind: EventKind,
}

/// 事件记录器；跨线程写入，测试线程读取。
#[derive(Default)]
pub struct EventLog {
    events: Mutex<Vec<RecordedEvent>>,
}

impl EventLog {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> MutexGuard<'_, Vec<RecordedEvent>> {
        self.events
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn push(&self, event: RecordedEvent) {
        self.lock().push(event);
    }

    pub fn snapshot(&self) -> Vec<RecordedEvent> {
        self.lock().clone()
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    /// 折叠 OS 的重复投递，读取客户端可见的逻辑事件序列。
    ///
    /// Windows 对进程内的 UIA 事件监听器把每个事件投递两次（一次来自
    /// `UIAutomationCore.dll`，一次来自 `RPCRT4.dll`）；进程外客户端只收到
    /// 一次。两次投递不保证相邻：同一阶段里有两个逻辑事件时，客户端可能
    /// 看到 `A B A B` 而不是 `A A B B`，只折叠相邻重复会把两个逻辑事件读成
    /// 四条，等待“恰好两条”的断言因此永远不收敛。
    ///
    /// 这里折叠最近两条不同事件之内的重复身份：既容忍两个投递源交错，也
    /// 保留对 provider 重发的可见性——重发如果出现在更长间隔之后仍然会被
    /// 读出来。provider 只投递一次由事件规划器单元测试与进程外验收固定。
    /// 测试在每个阶段之间清空记录，避免跨阶段折叠。
    pub fn distinct(&self) -> Vec<RecordedEvent> {
        let events = self.lock();
        let mut distinct: Vec<RecordedEvent> = Vec::new();
        for event in events.iter() {
            let len = distinct.len();
            let repeated =
                len >= 1 && distinct[len - 1] == *event || len >= 2 && distinct[len - 2] == *event;
            if !repeated {
                distinct.push(event.clone());
            }
        }
        distinct
    }

    pub fn distinct_count(&self, predicate: impl Fn(&RecordedEvent) -> bool) -> usize {
        self.distinct()
            .iter()
            .filter(|event| predicate(event))
            .count()
    }
}

// 事件回调里不读取 sender 的属性：UIA 可能在投递事件的同一线程上
// 同步回调，再进入 provider 会把事件投递变成重入查询。记录器只保存事件
// 身份与值；测试在回调返回后再从发布树读取名称与状态。
fn record(log: &EventLog, kind: EventKind) {
    log.push(RecordedEvent { kind });
}

fn focus_is_local(sender: &Ref<IUIAutomationElement>, process_id: u32) -> bool {
    // 聚焦订阅是全局的，必须过滤其它进程；这里是回调里唯一允许的读取，
    // 失败时保守地丢弃，避免把桌面噪声算进本窗口。
    let Some(element) = sender.as_ref() else {
        return false;
    };
    unsafe { element.CurrentProcessId() }
        .map(|current| current >= 0 && current as u32 == process_id)
        .unwrap_or(false)
}

fn variant_value(variant: &VARIANT) -> EventValue {
    // 安全：按 provider 实际写入的 VARIANT 类型读取对应联合字段。
    unsafe {
        let inner = &variant.Anonymous.Anonymous;
        let value = &inner.Anonymous;
        if inner.vt == VT_BOOL {
            EventValue::Bool(value.boolVal.0 != 0)
        } else if inner.vt == VT_I4 {
            EventValue::Integer(value.lVal)
        } else if inner.vt == VT_R8 {
            EventValue::Real(value.dblVal)
        } else if inner.vt == VT_BSTR {
            EventValue::Text(value.bstrVal.to_string())
        } else {
            EventValue::Empty
        }
    }
}

#[implement(IUIAutomationEventHandler, Agile = false)]
struct AutomationEventRecorder {
    log: Arc<EventLog>,
}

impl IUIAutomationEventHandler_Impl for AutomationEventRecorder_Impl {
    fn HandleAutomationEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
        eventid: UIA_EVENT_ID,
    ) -> WinResult<()> {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            record(&self.log, EventKind::Automation(eventid.0));
        }));
        Ok(())
    }
}

#[implement(IUIAutomationPropertyChangedEventHandler, Agile = false)]
struct PropertyEventRecorder {
    log: Arc<EventLog>,
}

impl IUIAutomationPropertyChangedEventHandler_Impl for PropertyEventRecorder_Impl {
    fn HandlePropertyChangedEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
        propertyid: UIA_PROPERTY_ID,
        newvalue: &VARIANT,
    ) -> WinResult<()> {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            record(
                &self.log,
                EventKind::Property(propertyid.0, variant_value(newvalue)),
            );
        }));
        Ok(())
    }
}

#[implement(IUIAutomationStructureChangedEventHandler, Agile = false)]
struct StructureEventRecorder {
    log: Arc<EventLog>,
}

impl IUIAutomationStructureChangedEventHandler_Impl for StructureEventRecorder_Impl {
    fn HandleStructureChangedEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
        changetype: windows::Win32::UI::Accessibility::StructureChangeType,
        _runtimeid: *const windows::Win32::System::Com::SAFEARRAY,
    ) -> WinResult<()> {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            record(&self.log, EventKind::Structure(changetype.0));
        }));
        Ok(())
    }
}

#[implement(IUIAutomationFocusChangedEventHandler, Agile = false)]
struct FocusEventRecorder {
    log: Arc<EventLog>,
    process_id: u32,
}

impl IUIAutomationFocusChangedEventHandler_Impl for FocusEventRecorder_Impl {
    fn HandleFocusChangedEvent(&self, sender: Ref<IUIAutomationElement>) -> WinResult<()> {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if focus_is_local(&sender, self.process_id) {
                record(&self.log, EventKind::Focus);
            }
        }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(id: i32, value: EventValue) -> RecordedEvent {
        RecordedEvent {
            kind: EventKind::Property(id, value),
        }
    }

    fn log(events: &[RecordedEvent]) -> EventLog {
        let log = EventLog::default();
        for event in events {
            log.push(event.clone());
        }
        log
    }

    #[test]
    fn adjacent_duplicate_deliveries_fold_into_one_logical_event() {
        let first = property(1, EventValue::Bool(false));
        let second = property(1, EventValue::Bool(true));
        let log = log(&[first.clone(), first.clone(), second.clone(), second.clone()]);
        assert_eq!(
            log.distinct(),
            vec![first, second],
            "A A B B reads as two logical events"
        );
    }

    #[test]
    fn interleaved_duplicate_deliveries_fold_into_the_same_sequence() {
        let first = property(1, EventValue::Bool(false));
        let second = property(1, EventValue::Bool(true));
        let log = log(&[first.clone(), second.clone(), first.clone(), second.clone()]);
        assert_eq!(
            log.distinct(),
            vec![first, second],
            "A B A B reads as the same two logical events"
        );
    }

    #[test]
    fn a_resend_after_a_longer_gap_stays_visible() {
        let first = property(1, EventValue::Bool(false));
        let second = property(2, EventValue::Bool(true));
        let third = property(3, EventValue::Bool(false));
        let log = log(&[first.clone(), second.clone(), third.clone(), first.clone()]);
        assert_eq!(
            log.distinct().len(),
            4,
            "a repeat beyond the fold window is still reported"
        );
    }
}
