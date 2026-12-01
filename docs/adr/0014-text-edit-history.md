---
status: superseded-in-part
date: 2026-11-22
superseded_by: [0019]
---

# Text edit history is runtime-local and the model stays the value authority

A plain `text-input` now keeps bounded undo/redo history in the headless runtime. Consecutive single-scalar inserts are coalesced into one bounded undo entry; each backspace, delete-forward, multi-scalar insert, whole-value replacement or composition commit records its own entry. Undo and redo re-dispatch exactly one `on:input`, so the application model remains the authority for the value; the runtime never silently rewrites the editor's value behind the model. There is no new prop, no host-owned editor state and no widget layer.

## Decision

`Runtime::undo_node` and `Runtime::redo_node` take a `NodeId`; `NodeOperation::Undo` and `NodeOperation::Redo` name the operation in existing typed errors. Every mounted text input owns a `TextHistory` in its local edit state:

- An entry stores the full local state **before** and **after** the edit: committed value, caret, anchor and normalized selection. Redo restores the recorded post-edit state, not the caret position at the moment undo happened; moving the caret between an edit and its undo therefore cannot corrupt redo.
- The edit records the value **actually committed by the handler**. After the edit's refresh, the runtime reads the input's committed `value` attribute, clamps caret/anchor/selection to it, and only then records the entry. Handler-rewritten or truncated values are recorded as committed.
- Entries whose before and after committed values are equal are dropped. Such an edit is not a committed edit: it neither creates history nor clears redo.
- A run of consecutive single-scalar inserts merges into one undo entry. The entry keeps the first insert's `before` and the latest insert's `after`; every typed scalar still dispatches one `on:input`, but undo and redo dispatch once for the whole run. A run ends at **64 scalars**, at a non-whitespace scalar after whitespace (whitespace attaches to the preceding run; leading whitespace is its own run), and at any caret/selection movement, focus change, backspace, delete-forward, multi-scalar insert, whole-value replacement, composition start/commit, undo/redo or external replacement. The policy is deterministic and timer-free.
- Backspace, delete-forward, multi-scalar insert, whole-value replacement and composition commit each record at most one entry and end the current run. Caret/selection movement, focus changes and composition start/update/cancel record nothing and dispatch nothing. Composition commit restores the state from before composition started (`base_caret`/`base_anchor`/`base_selection`), not the temporary preedit caret.
- `Runtime::replace_text_node` is a local whole-value edit: it ignores the selection, dispatches one `on:input`, places the caret at the end of the replacement and records one entry when the committed value changes. It preserves the existing history instead of clearing it, because it represents a user edit (for example UIA `ValuePattern.SetValue`), not a model-side external replacement. A replacement identical to the current value is a silent no-op: no `on:input`, no entry.
- Undo and redo are silent `Ok(())` no-ops on an empty stack. A successful application dispatches exactly one `on:input` with the recorded value; a merged run restores its whole before/after state and redo remains one step. A new committed edit clears the redo stack.
- Undo/redo during composition, on disabled inputs, non-text nodes, foreign runtimes, stale nodes, hidden windows or close-suspended windows returns the existing `DispatchError` shapes and never writes the model.

**Exact restoration is promised only for an identity handler** that stores the dispatched value unchanged. A truncating or normalizing handler keeps model authority: the undo/redo dispatch still runs exactly once and the committed value is whatever that handler stores. Tests cover both the identity round trip and truncating/normalizing handlers separately.

## External replacement

Each history records the last committed value observed by refresh. A value change seen at refresh without a local edit in flight is an external replacement and clears both stacks. A local edit marks its own settlement before dispatching, so the handler's model write is not mistaken for an external change. [ADR-0019](0019-text-edit-origin-and-revision.md) refines this detection with the per-mount edit lineage; the history consequences recorded here are unchanged.

`Runtime::input(label, value)` is explicitly an external whole-value replacement: it clears both stacks and still dispatches one `on:input`. A shared `Signal` edit in another window changes this input's value externally and therefore invalidates its history; the history never crosses inputs or windows.

## Composition and visibility

A composition commit is one committed edit and one history entry. Starting, updating or cancelling a composition records nothing; cancel still restores the pre-composition state without an `on:input`. Undo/redo during an active composition is rejected with `DispatchError::Rejected { reason: "text input is composing" }`.

Hidden windows keep their activation, tree and history, but dispatch is rejected with `DispatchError::Hidden` until the window is shown again. Per-input histories are independent inside one window and across windows.

## Capacity and unmount

Each input keeps at most 100 entries and at most 256 KiB of snapshot text per stack (undo and redo measured separately). Pushing evicts the oldest entries until both limits hold; a single entry larger than the byte budget is dropped rather than retained. This bounds history memory per input without a global budget or a new public configuration surface.

Unmounting an element clears its undo and redo stacks, the observed value and the local-settlement flag, so a dead element slot retains no history snapshot text or observed value. The element slot itself and its committed `value` attribute (and any composition preedit) remain until the Runtime is dropped; this ADR bounds history memory, not the existing element-table lifetime. The paths that unmount a branch (`release_nodes`, a replaced `Show` branch and removed `For` items) all clear history before disposing the Owner. Remounting creates a new Node ID and a fresh empty history; an old Node ID is `StaleNode`.

## Revision/origin protocol

The SDK's original target — `value` carrying an origin and revision, external resets arriving under an independent revision, and selection policy chosen per replacement reason — is delivered by the runtime-local edit lineage in [ADR-0019](0019-text-edit-origin-and-revision.md). That ADR supersedes this section and records the classification of settlements, stale deliveries and external resets, the selection policy, composition cancellation, the internal trace, the host boundary and the remaining same-value limitations.

The history rules in this ADR are unchanged. History is runtime-local and identified by the input's Node ID; entries store the committed value; exact caret/anchor/selection restoration is promised only for identity handlers; a remount gets a fresh empty history. ADR-0019 adds the per-mount origin and revision that classify deliveries on top of this history, so a committed value change not caused by this input's own edit applies and clears both stacks instead of being inferred from value comparison alone.

Application-selected selection policies keyed by replacement reason remain out of scope; the deterministic defaults are recorded in ADR-0019.

## Considered options

- **Host-owned or widget-owned history**: the Windows host would need a second editor state and history could not be tested headlessly. Rejected; the runtime owns local edit state and the host only maps messages.
- **History in the application model**: applications would have to opt in with a new prop and implement undo themselves, and the framework could not invalidate histories on shared-Signal changes. Rejected for plain text inputs.
- **Storing only the pre-edit snapshot and inferring redo at undo time**: caret/selection movements between edit and undo would change what redo restores. Rejected in favor of recording both sides at commit time.
- **Unbounded history**: long typing sessions and imported multi-megabyte values would retain arbitrary text. Rejected; bounded stacks evict oldest entries.
- **One history per window or application**: undo would be ambiguous between inputs and could leak text across windows. Rejected; histories are per input and per window.
- **Timer-based typing runs**: the runtime would need a clock, tests would depend on sleep, and the same keystrokes would group differently by typing speed. Rejected; boundaries are deterministic content/edit events plus a fixed scalar bound.
- **Coalescing every insert and delete**: one undo could remove an unrelated paste or deletion. Rejected; only consecutive single-scalar inserts merge, and every other edit kind ends the run.

## Consequences

The Windows host maps Ctrl+Z/Ctrl+Y on the focused enabled text input to `Runtime::undo_node`/`redo_node` and requests reveal and repaint; undo/redo do not use the clipboard and do not change the demo in this milestone. Visible host acceptance is recorded in [stage-three 文本编辑历史验收](../acceptance/stage-three-文本编辑历史-验收.md). The runtime API is headless and deterministic: tests drive words, spaces, the 64-scalar run bound, movement, focus changes, backspace/delete, paste-shaped inserts, composition, CJK and emoji, external replacements, shared Signals, visibility, caps and unmounting through public runtime entry points, plus one runtime-internal test that inspects a dead slot to prove history text was released.
