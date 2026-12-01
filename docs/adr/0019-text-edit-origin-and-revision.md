---
status: accepted
date: 2026-11-26
supersedes: [0014]
---

# Text edit lineage classifies settlements, stale values and external resets

Every mounted text input owns a local edit lineage: an opaque origin from its mount generation and a monotonic revision advanced by every local edit. At each refresh the committed `value` is classified as the settlement of the pending edit (including a handler-normalized or truncated value), a stale settlement of an older revision that must be ignored, or an independent external reset that is applied and clears history. The app-facing `value` stays a plain `String`; the Windows host stays a message mapper; the model remains the value authority. This records the contract delivered by #280 and #281 and supersedes the deferral in [ADR-0014](0014-text-edit-history.md#revisionorigin-protocol). The visible acceptance is recorded in [stage-three 外部替换与组合验收](../acceptance/stage-three-外部替换与组合-验收.md).

## Decision

### Edit lineage

- Every mounted text input owns an `EditLineage`. The **origin** is the Node ID generation minted at mount. A same-key remount creates a new Node ID and therefore a new origin, a fresh revision and empty history; the old Node ID remains `StaleNode`, so a delivery from the previous mount cannot write into the new one.
- A monotonic **revision** advances once per local edit. Insert, backspace, delete-forward, whole-value replacement, composition commit, undo/redo and the host clipboard edits all dispatch through one path: the editor adopts the new text, advances the revision, records the dispatched digest in the in-flight window, and then calls `on:input` exactly once.
- The lineage keeps the last observed committed value, a **settled watermark** and a bounded window of the latest 256 dispatched edits `{revision, digest}`. The watermark guarantees a settled revision can never become pending again while an older record is still inside the window.
- The value binding contributes a **turn epoch** captured before the handler runs: for a `Signal` it is the write count, which advances even for an equal write; for a `Memo` it is the value-change revision; for a `Field` it is the field write-attempt epoch, which advances when a `Store` transaction updates a row that was live when the transaction began, equal writes included (a row inserted or removed by that transaction is not an update attempt). For a same-turn, non-flush handler update, a generic `Store::update` closure reports the row it updated, not the field it wrote, so an update of another field on the same row also advances the attempt epoch for every field of that row that has an editor consumer; a stale or in-flush real change is recorded per changed `(RowId, FieldId)` instead. Static and `once` bindings have no epoch. Each recorded attempt advances the epoch at most once. A same-turn attempt recorded outside a flush is applied before the dispatch of the turn's text edit, exactly as `Signal::set` advances the write count synchronously inside the handler: a `Backspace`/`Delete` default edit that follows an `on:keydown` update of the same row already sees the write in its dispatch snapshot and is not settled back to the committed value by it, while a write made after the dispatch (for example in `on:input`) advances the epoch and settles that edit. A turn dispatches at most one text edit: an edit requested from inside a handler is queued and dispatched in a fresh turn that applies the attempts current for that turn, so "before the dispatch" is unambiguous. A row removal is not an update attempt: the removed rows' per-field and per-row attempts are applied in flush step 0 after the dispatch, so a deletion committed in the edit's own turn settles that edit to the last committed value even when an `on:keydown` handler removed the row before the default edit. A real field change always advances the epoch when a flush applies the commit, including commits tagged with an earlier turn or issued during a flush, so a mounted editor re-observes and settles to the committed value instead of keeping stale local text. An equal write (no field change) is the "handler processed this edit" signal: it advances the epoch before a later dispatch in the same turn or, if still unapplied, in the flush step 0 of the turn that recorded it, and only if it was recorded outside a flush. A flush that fails before the value stage completes retains the committed changes for the retry but does not re-apply the consumed `Commit::updated` attempt slice; retained `ChangeSet::fields` entries (stale or in-flush real changes) and removed rows are re-noted on every retry, which only re-advances their per-field or per-row epochs. A structure error after the value stage does not retain the log: deletions are purged and the consumed commits are dropped once values have run. An equal attempt left over from a turn that ended before step 0 (for example a handler fault), issued during a flush, or carried over from an earlier flush of the same turn is dropped without advancing the epoch, so a later edit is not settled as if its handler had written the value. A commit recorded outside any turn carries the latest turn's id: a flush that runs before the next `begin_turn` still applies it, and only entries that survive into the next turn are dropped.

### Classification at refresh

The input's committed `value` attribute is read at every refresh; the first refresh only initializes the observed value. For each later refresh:

- **No pending edit** (the newest revision is settled): an equal value confirms synchronization and records nothing; a value whose digest matches an older in-flight record is a stale settlement of that revision; any other value is an external reset.
- **A pending edit**: a matching digest is that edit's **settlement**, including a handler-normalized or truncated value; the committed value is recorded in history and the caret and selection clamp to it. A digest of an older revision is a **stale settlement**: the newest local text is kept, the model is not written and history is not cleared. Another value settles the edit when the handler wrote the value binding in that turn or the observed value changed in the same turn; without a binding write, an unchanged committed value is delivery lag (the editor keeps its local text) and a changed value observed in a later turn is an external reset. A row deletion is not a binding write: the binding retains its last committed value and reports `FieldMissing`. A deletion committed in the edit's own turn advances the field attempt epoch (step 0 applies the removal after the dispatch), so that pending edit settles to the last committed value. A deletion observed only after the edit's turn is delivery lag for an edit that is still pending: an editor with a pending local edit keeps that text until it unmounts, while a settled editor shows the last committed value. Each dispatch records the turn it was dispatched in; only that turn's value stage may treat an attempt-epoch difference as a handler write for the edit, and a refresh in any other turn does not consume the identity to settle the edit. A command that finishes with an error (before or after the value stage) therefore keeps the pending edit and its dispatch-time identity, and a later deletion still follows the delivery-lag rule. The dispatch is abandoned when the handler panics (on the apply path or the composition path), or when a composition commit fails before publishing and its local frame is rolled back; a plain handler `Err` (`HandlerFailed`) does not abandon the dispatch. Abandonment applies to the current dispatch only: delivery lag no longer applies to it, while an older pending edit keeps its own delivery lag. After abandonment a later deletion treats the residual local text as an external reset, applies the last committed value and reports `FieldMissing` in that frame, instead of keeping the text until unmount.
- After a settlement the watermark advances past that revision; a later delivery of an older value is a stale settlement, never a rollback of the newest text.
- Settlement does not rewrite the model: a handler that normalizes, truncates or refuses still decides the committed value, and history entries store that committed value.

### External reset

A value that is not produced by the current or a previous local edit is applied: both history stacks and the in-flight window are cleared, the committed value is adopted, and the selection policy below runs. `Runtime::input` remains the explicit whole-value replacement path and keeps its history-clearing behavior.

- An empty value sets caret and anchor to 0 and removes the selection.
- A non-empty value clamps caret and anchor to the character length.
- A selection wholly inside the new value is preserved; a selection extending past the end collapses to the end.
- Offsets stay character-based and never split UTF-8: CJK and non-BMP scalars count as one character each.

### Composition

Composition start, update and cancel remain non-edits: they advance no revision, record no history and dispatch no `on:input`. A composition commit is one local edit and one history entry. An external reset during composition cancels the composition: the preedit is discarded without `on:input`, the new value is applied, the caret moves to the end and the selection is cleared. The trace records whether the reset cancelled a composition.

### Reducer trace

A bounded internal ring of 64 entries records `LocalEdit`, `Settlement { normalized }`, `StaleSettlement { current, stale }`, `ExternalReset`, `CompositionCancelledByReset` and `Remount`. It is a runtime-internal test seam with no public accessor; observable behaviour remains the value, caret, anchor, selection, history and the existing typed dispatch errors.

### Host boundary

The Windows host is a message mapper: it owns no origin, revision, second value tree or second selection model. Keyboard, IME, clipboard and UIA paths all reach the same runtime reducer. When an external reset cancels the runtime composition while the OS IME still holds a composition string, the host cancels the OS composition (`ImmNotifyIME`/`CPS_CANCEL`) before presenting the next changed frame. Without that, the next `WM_IME_COMPOSITION` update would resurrect the preedit from the cancelled composition and a later candidate confirmation would commit it.

### Known limitations

- A handler that normalizes a value through a `Memo` back to the value observed before the edit is indistinguishable from a deferred delivery, because a `Memo` revision advances only on a changed result. Equal-value `Signal` writes are not affected: the write count advances. Only a changed `Memo` value settles an edit through a `Memo` binding.
- A failed edit command retains its pending edit and dispatch-time turn identity. If the handler never wrote the model, a later deletion keeps the typed text on screen until the widget unmounts; the runtime then forgets it without reporting that the value was never committed.
- With a plain `String` binding, an external value identical to a digest still retained in the in-flight window is classified as a stale settlement, not an external reset. `Runtime::input` is the explicit path for such a replacement.

## Considered options

- **Host-owned origin and revision**: the Windows host would need a second editor state and the classification could not be tested headlessly. Rejected; the runtime owns local edit state and the host maps messages.
- **A public `TextValue`/origin/revision type**: applications would have to adopt a new value protocol and existing `String` bindings would break. Rejected; the origin and revision are runtime-local and the app-facing value stays `String`.
- **Revision carried through the application model**: every handler would be responsible for echoing a revision, and a handler that normalizes or refuses a value could not express settlement. Rejected; the committed value at refresh is the authority.
- **Roll back to the newest committed value on every delivery**: a lagging model would erase newer typing. Rejected; the newest local text is kept until the current or a newer revision settles.
- **Clearing history on every value change**: the handler's own model write would clear history after each edit. Rejected; settlement and stale values are distinguished from external resets.
- **Unbounded in-flight window**: a long session or an imported value would retain arbitrary text. Rejected; the window keeps the latest 256 digests, and older records fall back to the documented external-reset rule.
- **A public trace API**: applications would couple to internal classification steps. Rejected; the trace is a bounded internal test seam.

## Consequences

The origin/revision protocol is delivered entirely in the headless runtime plus the existing host mapping. SDK applications keep binding `String` and keep writing the model from `on:input`; the editor no longer loses newer text when the model lags, no longer treats its own settlement as an external reset, and applies genuine external resets deterministically, including during composition. History rules from [ADR-0014](0014-text-edit-history.md) are unchanged: entries store committed values, runs and capacity limits stay as recorded, and exact caret/anchor/selection restoration is still promised only for identity handlers.

Application-selected selection policies keyed by replacement reason, detecting a same-value external reset through a plain `String` binding, cross-input or application-level undo, rich and multi-line text, CRDTs and remote cursors remain out of scope. The runtime API is headless and deterministic: the lineage tests drive settlements, normalization, stale deliveries, deferred Memo writes, remounts and composition cancellation through public runtime entry points and inspect the bounded trace.
