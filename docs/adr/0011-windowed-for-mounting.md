---
status: accepted
date: 2026-11-23
supersedes: [0010]
superseded_by: [0048]
---

# ADR-0011: Windowed `For` mounting over a declared row extent

ADR-0010 kept every row mounted and relied on viewport culling for paint, shaping and hit-testing. That contract cannot hold for large lists: full mounting is O(rows) in snapshot size, snapshot clone and Taffy layout on every scroll rebuild. The extended benchmark proves it. At 900×700 on the reference machine, a full list builds a 10,000-row scene in ≈294–363 ms, clones a 50,030-element snapshot in ≈11 ms and spends ≈15 ms building the snapshot itself; 5,000 rows already cost ≈126–139 ms per scroll rebuild. Scrolling at that cost is not viable, so this ADR introduces a committed visible-row window for `For`. It supersedes ADR-0010 only for For nodes that opt in; every other element keeps the full-mounting contract.

## Decision

A `For` may declare a uniform `row-height` in logical points. A `For` without `row-height` keeps mounting every row exactly as ADR-0010 describes. A `For` with `row-height` is windowed:

- The declared `row-height` is the outer height of one row slot, and the For's parent must be a zero-gap vertical container. The For inserts the mounted rows between two spacer `view` elements: the top spacer is `first_row × row-height` tall, the bottom spacer is `(total_rows − first_row − mounted_rows) × row-height` tall. Layout therefore reports the same content extent `total_rows × row-height` for every window, and the scrollbar thumb, maximum offset and reveal geometry derive from that declared extent rather than from the mounted subset.
- The snapshot contains the mounted rows and the two spacers only. `PresentationSnapshot` gains row-band metadata for each windowed For: an opaque stable band key, the top spacer's `NodeId`, the declared row height, the first mounted row index and the total row count. The snapshot stays `Eq + Send + Sync + 'static`; the row height is carried as a resolved `Length`.
- `Scene::row_bands()` reports the band geometry from the same layout pass: content top, row height, first row and total rows. The host uses it to translate its scroll offset and viewport height into a row range. This is the structural seam: **the host/renderer never filters a snapshot**; it computes `(first, count)` from scene geometry for every band and passes the whole set to `Runtime::set_row_windows(window, &[(band, RowWindow)])`. The runtime is the only party that mounts or unmounts rows.

## Window updates

- A window is `RowWindow::new(first, count)` clamped to the band's total. `Runtime::set_row_windows(window, &[(band, RowWindow)])` applies a batch as one atomic structural turn: it validates every band first (live window, band belongs to this window's committed tree and declares `row-height`, no duplicate band), then refreshes that window's tree once, mounts entering rows, unmounts leaving rows and resizes the spacers. `TurnReport::changed` is true exactly when the turn advanced the window tree's presentation revision (rows mounted/unmounted, spacer heights, focus cleared, value bindings); an empty or already-applied batch is free and neither refreshes nor changes the revision. `set_row_window(window, band, first, count)` is the single-band convenience form with the same semantics.
- A batch with one stale, foreign or duplicate band applies none of its bands. If a row factory fails during the turn, every band request in the batch is rolled back to its pre-turn window; bands that already committed their new window are refreshed individually so committed rows and spacer heights return to the old window; a value-only pass then evaluates the bindings of the remounted rows, so dynamically bound text and attributes do not come back empty. The repair runs inside the same panic boundary and tree context as a normal refresh. Rows restored that way remount with fresh node identities; a focused row that the failed turn unmounted stays cleared under the window-unload policy instead of being reassigned. If the old rows themselves cannot remount (the same factory failure), the request map is reconciled to the window that is actually committed so the next ordinary refresh never moves a band the host did not request. The host keeps its committed scene and records the failure as a recoverable diagnostic instead of ending the session; the error surfaces to direct `Runtime` callers as `WindowError::Mount`.
- Window sync normally adds at most one scene build to a frame and never runs a row factory inside scene building: `ensure_scene` is a pure first pass that returns the first-pass scene with the pending per-band targets, and the batch is applied outside `Scene::build`. When the batch reports `changed`, the host rebuilds with the fresh snapshot (pass 2); otherwise it reuses the first-pass scene. An input-driven sync applies it at the input boundary; the paint path applies it after its first pass and before painting, so no frame paints stale row geometry. The one exception is a blur handler that rewrites the tree: the first pass is invalidated, so the host rebuilds it once from the fresh snapshot and retries the batch (bounded to one retry, never a loop); if the retried batch then reports `changed`, that frame builds three scenes (first pass, rebuilt first pass, pass 2). The retry only runs when focus is leaving the window and blur handlers rewrite the tree. The band's top spacer is anchored at the list's content top regardless of the mounted range, so the second pass is exact; a third window pass is never needed. (Reveal keeps its own ADR-0010 budget of at most two rebuilds and runs before window sync.)
- Scrolling while the row window stays the same changes only `SceneEnv`'s offset and rebuilds no snapshot. The window is `first = floor((offset - band_top) / row_height)` and `count = ceil((offset - band_top + viewport_height) / row_height) - first`: the trailing `count` grows as soon as the viewport bottom enters another row, even while `first` is unchanged, and crossing the leading row boundary changes `first`. Each such window change is applied in the batch, rebuilds the snapshot once and costs O(visible rows), independent of the total. Nested bands are included in the same batch: a band whose containing outer row leaves the window in that turn dies with its owner and does not reject the batch. A window change is not an offset change and does not reset the host's wheel accumulator or its sub-notch residue (ADR-0010); it neither reorders the model nor alters wheel-to-pixel conversion. The full keyed order is cached against the row-set projection and only remapped when that projection changes, so a window update does not rescan the model.
- A windowed For mounts rows even when no host window has been reported yet: it falls back to a fixed default window from row 0. The first host pass corrects it. Headless `Runtime` users that never report a window keep the default window, not full mounting.

## Identity and lifecycle

- Rows are keyed by the `For` key. While a row stays inside the window it keeps its `NodeId`, owner, once values, caret, selection, composition and history.
- A row that leaves the window is unmounted with its owner and local state. When it re-enters it is mounted fresh: a new `NodeId`, a new owner, fresh once values and fresh local edit state; the previous `NodeId` reports `Stale`.
- Reorder, filter and removal compute the full keyed order from the row set before windowing, so duplicate-key rejection is unchanged and a mounted key can never appear twice. Filtering only changes which rows are mounted; it never deletes store data. The key selector is an identity projection: while the row-set projection is unchanged its mapped order is reused, so it must not depend on mutable row fields.
- `Scene::elements()` and `NodeStatus` are window-scoped for a windowed For: only mounted rows and the two spacers are committed elements. Rows outside the window have no scene element and no live Node ID. This is the deliberate difference from ADR-0010.

## Focus, Tab and IME

The focused row is kept mounted while it is inside the window plus one row of overscan. If a scroll would leave it more than one row outside, the host blurs it and cancels any composition before applying the new window; the candidate window is hidden by the ordinary focus-loss path. This is the frozen policy:

- scrolling the focused row out of the window with at most one row of grace keeps it mounted, and its caret and composition survive;
- scrolling further blurs it, cancels composition and commits nothing;
- Tab traverses only mounted, focusable elements in paint order; at the last mounted row Tab leaves the list for the next focusable element. Rows outside the window are not traversable until scrolling mounts them.

The runtime enforces the grace window as a backstop: when it computes a new window it expands it by at most one row on either side to keep a focused row mounted; if the focused row is still outside, the refresh clears the tree's focus instead of settling it to a mounted neighbour, so headless callers and stale hosts cannot turn a scroll into an implicit focus jump.

## Rejected alternatives

- **Renderer-side snapshot filtering.** The renderer cannot mount or unmount rows, cannot own row identity and cannot answer Node queries for unmounted rows. Culling remains a paint/hit accelerator over the committed snapshot (ADR-0010); windowing belongs to the runtime.
- **App-provided visible ranges.** Applications do not own the scroll offset or the viewport (ADR-0010); asking them to compute row ranges would create a second scroll model.
- **Per-row variable heights.** Variable extents require measured row caches and a different offset-to-index mapping. The milestone freezes uniform `row-height`; variable rows are future work.
- **Pinning the focused row at any distance.** A pinned far row cannot be laid out between spacers without mounting every intervening row, which defeats the window. The frozen policy above keeps the focus only within one row of grace.

## Consequences

- Long lists become O(visible rows) in snapshot size, layout and paint while keeping exact content extent, scrollbar and reveal geometry.
- The snapshot gains two `role="spacer"` `view` elements per windowed For, carrying inline `Height` declarations; scenes must accept zero-height elements and keep them hit-testable only outside the viewport, and tests that enumerate committed elements see the spacers.
- `Scene::elements()`, `NodeStatus`, focus traversal and IME candidate anchoring become window-scoped for windowed For nodes; tests and the UIA/scroll acceptance must assert that contract instead of the old full-mounting one.
- `scene_bench` reports snapshot build, snapshot clone, scene build, window-update cost, visible window size and element counts for 100, 1,000 and 10,000 rows; it remains a measurement, not a wall-clock assertion. The visible Windows acceptance at 100% and 150% covers a 10,000-row windowed list scrolling, editing, reordering and filtering (see `docs/acceptance/stage-three-窗口化-for-验收.md`).
