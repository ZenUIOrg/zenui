---
status: accepted
date: 2026-12-07
---

# 共享实时区域播报器

## 背景

ZenUI 此前只有逐组件附带的实时区域（例如 `Toast` 队列按礼貌级别投射 `status`/`alert` 角色，以及 `Field` 无效错误经局部实时区域播报），没有可供无自带区域的交互（如异步 action 等待提示、拖放到达、按钮切换或页面级反馈）复用的共享播报原语。若各组件各自拼装临时隐藏节点，很容易遗漏“先清空再延迟写入”（导致同一文本第二次不被读屏软件朗读）或错误地排队积压过时提示。

参考实现是 `vercel-labs/ui` @ `ae79760a20968c829485f14c938ff1e5659af02f` 的 `packages/core/src/foundation/platform/announce.ts`。

## 决策

- 在 `zenui-behavior`（公共路径 `zenui::ui::behavior::announce`）提供按实例持有的 `Announcer<Clk: Clock>`：
  - 遵循 ADR-0053，不设进程级全局播报器，时间全部来自注入时钟 `Clk`（支持 `RuntimeClock` 与 `FakeClock`），生命周期可通过 `bind_owner` 绑定到挂载 owner 的 `MountCx::on_cleanup`。
  - 维护 `AnnouncePriority::Polite`（`Role::Status`、`aria-live="polite"`）与 `AnnouncePriority::Assertive`（`Role::Alert`、`aria-live="assertive"`）一对独立的原子实时区域；`prepare()` 幂等地提前建好两个区域，防止读屏软件错过首次变更。
  - **清空后延迟写入与同优先级替换**：`announce(text, priority)` 忽略空文本；对非空文本立即清空对应优先级区域、取消同优先级上尚未写入的旧定时，并安排默认 100 ms（`DEFAULT_ANNOUNCE_DELAY`）后的写入。同优先级不排队、由新文本顶掉未写入的旧文本；连续两次相同文本都会经历“清空 -> 延迟写入”，因此读屏软件会读两次；`Polite` 与 `Assertive` 各自独立互不覆盖。
  - **可替换投递 seam**：提供 `AnnouncementSink`（观测 `Prepare`/`Clear`/`Write` 区域事件，供渲染适配器或测试接入）与 `set_override`/`clear_override`（直接截获 `(text, priority)` 投递，对应 UI SDK `setAnnouncer`）。
- 既有的 `Toast` 与 `Field` 实时区域继续保留各自组件语义；跨组件或无自带区域的播报（如异步 action `kernel::action::ActionRunner` 的等待播报）复用 `Announcer`。

## 后果

- 行为层与上层原语拥有确定性、可注入时钟测试的共享播报协议，不依赖宿主 OS 定时器或全局单例。
- 宿主/视图层只需把 `AnnouncementSink` 投影到一对原子 `status`/`alert` 实时区域，或在测试中替换为 `RecordingAnnouncementSink` / `set_override`。

## 考虑过的选项

- **进程级全局 `announce()` 函数**：与 UI SDK 浏览器按 `Document` 懒建 DOM 节点一致，但违背 ZenUI 多窗口/多 `Runtime` 隔离及注入时钟确定性测试原则。
- **队列式 FIFO 播报**：会把过时的中间态排队念完，违背实时区域语义（新状态应顶掉尚未朗读的旧状态）。
