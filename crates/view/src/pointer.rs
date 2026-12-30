//! 统一指针与滚轮输入契约。
//!
//! 鼠标、笔与触控共享同一组 typed 事件：down、move、up、cancel、enter、
//! leave 与 wheel。事件携带窗口逻辑坐标、目标局部坐标、目标矩形、命中路径、
//! 按键与指针身份；命中路径由宿主从当前已提交场景取得，是瞬时几何，不形成
//! 第二棵保留树（ADR-0047）。
//!
//! 宿主构造 [`PointerInput`]/[`WheelInput`] 并交给 runtime 路由；runtime 在
//! 已提交元素树上执行 capture/target/bubble 阶段，并派生 enter/leave、维护
//! 指针捕获与 click/dblclick 合成。输入描述本身不携带 runtime 状态。

use zenui_presentation::NodeId;

use crate::{Attr, Event, EventFlow, IntoHandlerOutcome, Modifiers, MouseButton, Point};

/// 逻辑坐标下的矩形；宽度与高度可为 0。
///
/// 指针载荷使用窗口逻辑坐标，与 [`Point`] 同一坐标系；不做 DPI 或范围校验。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Rect {
    /// 以左上角与尺寸构造矩形。
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// 左上角 x 坐标。
    pub const fn x(self) -> f32 {
        self.x
    }

    /// 左上角 y 坐标。
    pub const fn y(self) -> f32 {
        self.y
    }

    /// 宽度。
    pub const fn width(self) -> f32 {
        self.width
    }

    /// 高度。
    pub const fn height(self) -> f32 {
        self.height
    }

    /// 右边（不含）。
    pub const fn right(self) -> f32 {
        self.x + self.width
    }

    /// 下边（不含）。
    pub const fn bottom(self) -> f32 {
        self.y + self.height
    }

    /// 左上角。
    pub const fn origin(self) -> Point {
        Point::new(self.x, self.y)
    }

    /// 半开区间命中；零面积矩形不命中任何点。
    pub const fn contains(self, point: Point) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && point.x() >= self.x
            && point.x() < self.right()
            && point.y() >= self.y
            && point.y() < self.bottom()
    }
}

/// 指针类型；鼠标、笔与触控共享同一语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerType {
    /// 鼠标或触控板等间接指针。
    Mouse,
    /// 手写笔。
    Pen,
    /// 触控。
    Touch,
}

/// 一次指针事件的类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerEventKind {
    /// 指针按下。
    Down,
    /// 指针移动。
    Move,
    /// 指针抬起。
    Up,
    /// 指针交互被取消（捕获丢失、窗口失焦、设备取消）。
    Cancel,
    /// 指针进入元素。
    Enter,
    /// 指针离开元素。
    Leave,
    /// 指针捕获被释放或丢失。
    LostCapture,
}

/// 当前按下的指针按键集合。
///
/// 与 [`PointerEvent::button`] 的区别：`button` 是本次变化的具体按键，
/// `buttons` 是事件发生时的全集。触控没有按键，集合为空。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PointerButtons(u8);

impl PointerButtons {
    /// 没有按下的按键。
    pub const NONE: Self = Self(0);

    /// 以主键、次键、中键构造集合。
    pub const fn new(primary: bool, secondary: bool, middle: bool) -> Self {
        Self((primary as u8) | ((secondary as u8) << 1) | ((middle as u8) << 2))
    }

    /// 主键是否按下。
    pub const fn primary(self) -> bool {
        self.0 & 1 != 0
    }

    /// 次键是否按下。
    pub const fn secondary(self) -> bool {
        self.0 & 2 != 0
    }

    /// 中键是否按下。
    pub const fn middle(self) -> bool {
        self.0 & 4 != 0
    }

    /// 是否没有任何按键按下。
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 原始位集合；只有低三位有定义。
    pub const fn bits(self) -> u8 {
        self.0
    }
}

/// 指针下的一个元素层级；路径按“最深命中 → 根”排列。
///
/// `rect` 是元素在窗口逻辑坐标下的已提交边界盒；`local_size` 与
/// `inv_world_transform` 携带元素本地盒尺寸及场景→本地逆仿射矩阵，供拖拽与
/// 滑块适配器在任意 2D 变换下直接在元素本地坐标系计算比例与位移；`clip` 是
/// 这一级实际生效的裁剪，`scroll_offset` 与 `scroll_x` 是累计滚动偏移。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitLevel {
    node: NodeId,
    rect: Rect,
    local_size: (f32, f32),
    inv_world_transform: Option<[f32; 6]>,
    clip: Option<Rect>,
    scroll_offset: i32,
    scroll_x: i32,
}

impl HitLevel {
    /// 构造一个没有额外裁剪、没有滚动偏移的层级。
    pub const fn new(node: NodeId, rect: Rect) -> Self {
        Self {
            node,
            rect,
            local_size: (rect.width, rect.height),
            inv_world_transform: Some([1.0, 0.0, 0.0, 1.0, -rect.x, -rect.y]),
            clip: None,
            scroll_offset: 0,
            scroll_x: 0,
        }
    }

    /// 设置这一级元素的本地边框盒尺寸 `(width, height)`。
    pub const fn with_local_size(mut self, width: f32, height: f32) -> Self {
        self.local_size = (width, height);
        self
    }

    /// 设置这一级元素从场景坐标到本地坐标的逆仿射矩阵 `[a, b, c, d, tx, ty]`；奇异矩阵为 `None`。
    pub const fn with_inv_world_transform(mut self, inv: Option<[f32; 6]>) -> Self {
        self.inv_world_transform = inv;
        self
    }

    /// 设置这一级的裁剪矩形。
    pub const fn with_clip(mut self, clip: Option<Rect>) -> Self {
        self.clip = clip;
        self
    }

    /// 设置这一级边框盒已经应用的垂直滚动偏移。
    pub const fn with_scroll_offset(mut self, offset: i32) -> Self {
        self.scroll_offset = offset;
        self
    }

    /// 设置这一级边框盒已经应用的水平滚动偏移。
    pub const fn with_scroll_x_offset(mut self, offset: i32) -> Self {
        self.scroll_x = offset;
        self
    }

    /// 这一级的元素身份。
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// 这一级的已提交窗口逻辑矩形。
    pub const fn rect(self) -> Rect {
        self.rect
    }

    /// 这一级元素的本地边框盒尺寸 `(width, height)`（变换前）。
    pub const fn local_size(self) -> (f32, f32) {
        self.local_size
    }

    /// 这一级元素从场景坐标到本地坐标的逆仿射矩阵 `[a, b, c, d, tx, ty]`；奇异变换时为 `None`。
    pub const fn inv_world_transform(self) -> Option<[f32; 6]> {
        self.inv_world_transform
    }

    /// 将窗口逻辑坐标下的点通过本级逆变换映回元素本地坐标系；奇异变换返回 `None`。
    pub fn scene_to_local(self, scene_point: Point) -> Option<Point> {
        let [a, b, c, d, tx, ty] = self.inv_world_transform?;
        let x = f64::from(scene_point.x());
        let y = f64::from(scene_point.y());
        let lx = (f64::from(a) * x + f64::from(c) * y + f64::from(tx)) as f32;
        let ly = (f64::from(b) * x + f64::from(d) * y + f64::from(ty)) as f32;
        (lx.is_finite() && ly.is_finite()).then_some(Point::new(lx, ly))
    }

    /// 这一级实际生效的裁剪矩形；没有额外裁剪时为 `None`。
    pub const fn clip(self) -> Option<Rect> {
        self.clip
    }

    /// 这一级边框盒已经应用的垂直滚动偏移（逻辑像素）。
    pub const fn scroll_offset(self) -> i32 {
        self.scroll_offset
    }

    /// 这一级边框盒已经应用的水平滚动偏移（逻辑像素）。
    pub const fn scroll_x_offset(self) -> i32 {
        self.scroll_x
    }
}

/// 一次指针命中的完整路径；下标 0 是最深命中元素。
///
/// 路径是宿主从当前已提交场景派生的瞬时几何，只能在事件处理期间读取；
/// runtime 不保留它，也不按它重建结构。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HitPath {
    levels: Vec<HitLevel>,
}

impl HitPath {
    /// 由“最深命中 → 根”的层级构造；空路径表示没有命中元素。
    pub const fn new(levels: Vec<HitLevel>) -> Self {
        Self { levels }
    }

    /// 全部层级，最深命中在前。
    pub fn levels(&self) -> &[HitLevel] {
        &self.levels
    }

    /// 最深命中元素。
    pub fn target(&self) -> Option<NodeId> {
        self.levels.first().map(|level| level.node)
    }

    /// 路径是否为空。
    pub fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }

    /// 指定元素在路径中的层级。
    pub fn level(&self, node: NodeId) -> Option<&HitLevel> {
        self.levels.iter().find(|level| level.node == node)
    }

    /// 最深命中元素的矩形。
    pub fn target_rect(&self) -> Option<Rect> {
        self.levels.first().map(|level| level.rect)
    }

    /// 把窗口逻辑位置换算成最深命中元素的局部坐标。
    pub fn local_position(&self, position: Point) -> Option<Point> {
        let rect = self.target_rect()?;
        Some(Point::new(position.x() - rect.x(), position.y() - rect.y()))
    }
}

/// down/move/up/cancel/enter/leave 的 typed 载荷。
///
/// `target` 是最初命中的元素，`current_target` 随 capture/target/bubble 阶段
/// 变为正在运行处理器的元素。`position` 是窗口逻辑坐标；`local_position`
/// 与 `target_rect` 都相对最初命中的元素。`hit_path` 是本次事件的瞬时命中
/// 路径（最深命中在前）；捕获重定向时路径保持输入时的几何，目标矩形与局部
/// 坐标来自捕获时记录的层级。
#[derive(Debug)]
pub struct PointerEvent {
    kind: PointerEventKind,
    target: NodeId,
    current_target: NodeId,
    position: Point,
    local_position: Point,
    target_rect: Rect,
    hit_path: HitPath,
    pointer_id: u32,
    pointer_type: PointerType,
    primary: bool,
    button: Option<MouseButton>,
    buttons: PointerButtons,
    pressure: f32,
    modifiers: Modifiers,
    timestamp_ms: u64,
    flow: EventFlow,
}

impl PointerEvent {
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: PointerEventKind,
        target: NodeId,
        position: Point,
        local_position: Point,
        target_rect: Rect,
        hit_path: HitPath,
        pointer_id: u32,
        pointer_type: PointerType,
        primary: bool,
        button: Option<MouseButton>,
        buttons: PointerButtons,
        pressure: f32,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            kind,
            target,
            current_target: target,
            position,
            local_position,
            target_rect,
            hit_path,
            pointer_id,
            pointer_type,
            primary,
            button,
            buttons,
            pressure,
            modifiers,
            timestamp_ms: 0,
            flow: EventFlow::NONE,
        }
    }

    /// 设置宿主/运行时采样的单调时间戳（毫秒）。
    #[doc(hidden)]
    pub const fn with_timestamp_ms(mut self, timestamp_ms: u64) -> Self {
        self.timestamp_ms = timestamp_ms;
        self
    }

    /// 本次指针事件的单调时间戳（毫秒），供拖拽速度追踪与手势阈值计算。
    pub const fn timestamp_ms(&self) -> u64 {
        self.timestamp_ms
    }

    /// 本次事件的类别。
    pub const fn kind(&self) -> PointerEventKind {
        self.kind
    }

    /// 最初命中的元素；捕获/冒泡中的祖先处理器不应把它当作自身。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的元素；随路由阶段变化。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 指针在窗口逻辑坐标下的位置。
    pub const fn position(&self) -> Point {
        self.position
    }

    /// 指针相对事件目标（最初命中元素）的局部坐标。
    pub const fn local_position(&self) -> Point {
        self.local_position
    }

    /// 事件目标在窗口逻辑坐标下的已提交矩形。
    pub const fn target_rect(&self) -> Rect {
        self.target_rect
    }

    /// 本次事件的瞬时命中路径。
    pub const fn hit_path(&self) -> &HitPath {
        &self.hit_path
    }

    /// 宿主分配的指针身份；同一物理指针的 down→up 序列保持不变。
    pub const fn pointer_id(&self) -> u32 {
        self.pointer_id
    }

    /// 指针类型；鼠标、笔与触控共享同一套事件。
    pub const fn pointer_type(&self) -> PointerType {
        self.pointer_type
    }

    /// 是否为主指针；多指的额外触点返回 `false`。
    pub const fn is_primary(&self) -> bool {
        self.primary
    }

    /// 本次变化的具体按键；移动、enter/leave 与触控为 `None`。
    pub const fn button(&self) -> Option<MouseButton> {
        self.button
    }

    /// 事件发生时按下的全部按键。
    pub const fn buttons(&self) -> PointerButtons {
        self.buttons
    }

    /// 归一化压力，`0.0..=1.0`；鼠标按下为 `1.0`，未按下为 `0.0`。
    pub const fn pressure(&self) -> f32 {
        self.pressure
    }

    /// 事件发生时的修饰键快照。
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 停止后续捕获/冒泡阶段与全部默认动作；已提交的写入保留。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过默认动作，后续捕获/冒泡阶段继续。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费；消费同时抑制 click/dblclick 合成。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；down 上跳过默认同样抑制 click/dblclick 合成。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

/// 滚轮增量的逻辑刻度。
///
/// 一个传统滚轮齿为 `1.0`；`y` 为正表示滚轮远离用户（内容向上滚动），`x`
/// 为正表示向右滚动。宿主把平台增量换算到这个刻度后交给 runtime。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelDelta {
    x: f32,
    y: f32,
}

impl WheelDelta {
    /// 没有滚动。
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    /// 以水平、垂直刻度构造。
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// 水平刻度；正值为向右。
    pub const fn x(self) -> f32 {
        self.x
    }

    /// 垂直刻度；正值为滚轮远离用户。
    pub const fn y(self) -> f32 {
        self.y
    }
}

/// wheel 的 typed 载荷。
///
/// 轮子按指针下的命中路径路由；`target` 是最初命中的元素，`current_target`
/// 随阶段变化。宿主只在事件未被消费且未跳过默认时应用滚动默认动作。
#[derive(Debug)]
pub struct WheelEvent {
    target: NodeId,
    current_target: NodeId,
    position: Point,
    local_position: Point,
    target_rect: Rect,
    hit_path: HitPath,
    delta: WheelDelta,
    modifiers: Modifiers,
    flow: EventFlow,
}

impl WheelEvent {
    #[doc(hidden)]
    pub fn new(
        target: NodeId,
        position: Point,
        local_position: Point,
        target_rect: Rect,
        hit_path: HitPath,
        delta: WheelDelta,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            target,
            current_target: target,
            position,
            local_position,
            target_rect,
            hit_path,
            delta,
            modifiers,
            flow: EventFlow::NONE,
        }
    }

    /// 最初命中的元素。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的元素；随路由阶段变化。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 滚轮事件发生时的窗口逻辑指针位置。
    pub const fn position(&self) -> Point {
        self.position
    }

    /// 指针相对事件目标的局部坐标。
    pub const fn local_position(&self) -> Point {
        self.local_position
    }

    /// 事件目标在窗口逻辑坐标下的已提交矩形。
    pub const fn target_rect(&self) -> Rect {
        self.target_rect
    }

    /// 本次事件的瞬时命中路径。
    pub const fn hit_path(&self) -> &HitPath {
        &self.hit_path
    }

    /// 滚轮增量（逻辑刻度）。
    pub const fn delta(&self) -> WheelDelta {
        self.delta
    }

    /// 事件发生时的修饰键快照。
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 停止后续捕获/冒泡阶段与宿主滚动默认动作。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过宿主滚动默认动作，传播继续。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

/// 宿主注入的一次指针输入。
///
/// `hit_path` 为 `None` 表示指针下没有元素；`window` 标记输入所属的目录
/// 窗口，用于没有命中时的 hover 清理与 enter/leave；headless 根树省略它。
/// `time` 是宿主单调时钟给出的采样时刻，tap、long-press 与 pan 的持续时间
/// 都基于它；省略时为 0，headless 测试据此注入确定的时间线。
#[derive(Clone, Debug, PartialEq)]
pub struct PointerInput {
    kind: PointerEventKind,
    pointer_id: u32,
    pointer_type: PointerType,
    primary: bool,
    position: Point,
    button: Option<MouseButton>,
    buttons: PointerButtons,
    pressure: f32,
    modifiers: Modifiers,
    hit_path: Option<HitPath>,
    window: Option<crate::WindowTarget>,
    caret: Option<usize>,
    drag_word: Option<(usize, usize)>,
    drag_line: Option<(usize, usize)>,
    timestamp_ms: u64,
}

impl PointerInput {
    /// 构造一次指针输入；默认是主指针、无按键、无修饰键、无命中。
    pub fn new(
        kind: PointerEventKind,
        pointer_id: u32,
        pointer_type: PointerType,
        position: Point,
    ) -> Self {
        Self {
            kind,
            pointer_id,
            pointer_type,
            primary: true,
            position,
            button: None,
            buttons: PointerButtons::NONE,
            pressure: 0.0,
            modifiers: Modifiers::new(false, false, false, false),
            hit_path: None,
            window: None,
            caret: None,
            drag_word: None,
            drag_line: None,
            timestamp_ms: 0,
        }
    }

    /// 设置宿主采样的单调时间戳（毫秒）；为 `0` 时 runtime 自动回退到自身时钟。
    pub const fn with_timestamp_ms(mut self, timestamp_ms: u64) -> Self {
        self.timestamp_ms = timestamp_ms;
        self
    }

    /// 本次指针输入携带的单调时间戳（毫秒）。
    pub const fn timestamp_ms(&self) -> u64 {
        self.timestamp_ms
    }

    /// 设置本次变化的按键。
    pub const fn with_button(mut self, button: Option<MouseButton>) -> Self {
        self.button = button;
        self
    }

    /// 设置事件发生时按下的全部按键。
    pub const fn with_buttons(mut self, buttons: PointerButtons) -> Self {
        self.buttons = buttons;
        self
    }

    /// 设置归一化压力。
    pub const fn with_pressure(mut self, pressure: f32) -> Self {
        self.pressure = pressure;
        self
    }

    /// 设置修饰键快照。
    pub const fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// 设置命中路径；`None` 表示指针下没有元素。
    pub fn with_hit_path(mut self, hit_path: Option<HitPath>) -> Self {
        self.hit_path = hit_path;
        self
    }

    /// 标记输入所属的目录窗口。
    pub const fn with_window(mut self, window: crate::WindowTarget) -> Self {
        self.window = Some(window);
        self
    }

    /// 设置宿主按已提交场景算出的字符偏移。
    ///
    /// 只用于按住指针拖选文本：runtime 在按下进入文本输入后保存 anchor，
    /// 后续移动按这个偏移扩展 selection。其它指针输入省略它。
    pub const fn with_caret(mut self, caret: Option<usize>) -> Self {
        self.caret = caret;
        self
    }

    /// 设置拖选移动时指针所在词的字符区间（半开），供双击按词拖选扩展。
    pub const fn with_drag_word(mut self, word: Option<(usize, usize)>) -> Self {
        self.drag_word = word;
        self
    }

    /// 设置拖选移动时指针所在段落/行的字符区间（半开），供三击按段拖选扩展。
    pub const fn with_drag_line(mut self, line: Option<(usize, usize)>) -> Self {
        self.drag_line = line;
        self
    }

    /// 设置主指针标志。
    pub const fn with_primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }

    /// 宿主算出的拖选字符偏移；不在文本拖选中时为空。
    pub const fn caret(&self) -> Option<usize> {
        self.caret
    }

    /// 拖选移动时指针所在词的字符区间；不在词粒度拖选中或无词时为空。
    pub const fn drag_word(&self) -> Option<(usize, usize)> {
        self.drag_word
    }

    /// 拖选移动时指针所在段落/行的字符区间；不在段/行粒度拖选中时为空。
    pub const fn drag_line(&self) -> Option<(usize, usize)> {
        self.drag_line
    }

    /// 事件类别。
    pub const fn kind(&self) -> PointerEventKind {
        self.kind
    }

    /// 指针身份。
    pub const fn pointer_id(&self) -> u32 {
        self.pointer_id
    }

    /// 指针类型。
    pub const fn pointer_type(&self) -> PointerType {
        self.pointer_type
    }

    /// 是否为主指针。
    pub const fn primary(&self) -> bool {
        self.primary
    }

    /// 窗口逻辑位置。
    pub const fn position(&self) -> Point {
        self.position
    }

    /// 本次变化的按键。
    pub const fn button(&self) -> Option<MouseButton> {
        self.button
    }

    /// 事件发生时按下的全部按键。
    pub const fn buttons(&self) -> PointerButtons {
        self.buttons
    }

    /// 归一化压力。
    pub const fn pressure(&self) -> f32 {
        self.pressure
    }

    /// 修饰键快照。
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 命中路径。
    pub const fn hit_path(&self) -> Option<&HitPath> {
        self.hit_path.as_ref()
    }

    /// 输入所属的目录窗口。
    pub const fn window(&self) -> Option<crate::WindowTarget> {
        self.window
    }
}

/// 宿主注入的一次滚轮输入。
#[derive(Clone, Debug, PartialEq)]
pub struct WheelInput {
    delta: WheelDelta,
    position: Point,
    modifiers: Modifiers,
    hit_path: Option<HitPath>,
    window: Option<crate::WindowTarget>,
}

impl WheelInput {
    /// 构造一次滚轮输入。
    pub fn new(delta: WheelDelta, position: Point) -> Self {
        Self {
            delta,
            position,
            modifiers: Modifiers::new(false, false, false, false),
            hit_path: None,
            window: None,
        }
    }

    /// 设置修饰键快照。
    pub const fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// 设置命中路径。
    pub fn with_hit_path(mut self, hit_path: Option<HitPath>) -> Self {
        self.hit_path = hit_path;
        self
    }

    /// 标记输入所属的目录窗口；模态作用域按该树判断背景滚轮是否放行。
    pub const fn with_window(mut self, window: crate::WindowTarget) -> Self {
        self.window = Some(window);
        self
    }

    /// 输入所属的目录窗口。
    pub const fn window(&self) -> Option<crate::WindowTarget> {
        self.window
    }

    /// 滚轮增量。
    pub const fn delta(&self) -> WheelDelta {
        self.delta
    }

    /// 窗口逻辑指针位置。
    pub const fn position(&self) -> Point {
        self.position
    }

    /// 修饰键快照。
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 命中路径。
    pub const fn hit_path(&self) -> Option<&HitPath> {
        self.hit_path.as_ref()
    }
}

fn pointer_attr(event: Event) -> Attr {
    Attr::Event(event)
}

/// 注册元素最近命中的 pointerdown 处理器。
pub fn on_pointer_down<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerDown(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 pointerdown 处理器；从窗口根沿路径到命中元素。
pub fn on_pointer_down_capture<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerDownCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 pointerdown 处理器；从命中元素父级到窗口根。
pub fn on_pointer_down_bubble<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerDownBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近命中的 pointermove 处理器。
pub fn on_pointer_move<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerMove(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 pointermove 处理器。
pub fn on_pointer_move_capture<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerMoveCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 pointermove 处理器。
pub fn on_pointer_move_bubble<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerMoveBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近命中的 pointerup 处理器。
pub fn on_pointer_up<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerUp(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 pointerup 处理器。
pub fn on_pointer_up_capture<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerUpCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 pointerup 处理器。
pub fn on_pointer_up_bubble<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerUpBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近命中的 pointercancel 处理器。
pub fn on_pointer_cancel<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerCancel(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 pointercancel 处理器。
pub fn on_pointer_cancel_capture<R>(
    mut handler: impl FnMut(&mut PointerEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerCancelCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 pointercancel 处理器。
pub fn on_pointer_cancel_bubble<R>(
    mut handler: impl FnMut(&mut PointerEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerCancelBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 pointerenter 处理器；只在元素进入命中路径时在该元素上运行一次，
/// 不参与捕获/冒泡阶段。
pub fn on_pointer_enter<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerEnter(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 pointerleave 处理器；只在元素离开命中路径时在该元素上运行一次，
/// 不参与捕获/冒泡阶段。
pub fn on_pointer_leave<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::PointerLeave(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 lostpointercapture 处理器；在元素的指针捕获被释放或丢失时运行。
pub fn on_lost_pointer_capture<R>(mut handler: impl FnMut(&mut PointerEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::LostPointerCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近命中的 wheel 处理器。
pub fn on_wheel<R>(mut handler: impl FnMut(&mut WheelEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::Wheel(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 wheel 处理器。
pub fn on_wheel_capture<R>(mut handler: impl FnMut(&mut WheelEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::WheelCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 wheel 处理器。
pub fn on_wheel_bubble<R>(mut handler: impl FnMut(&mut WheelEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    pointer_attr(Event::WheelBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}
