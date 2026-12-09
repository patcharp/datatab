# Vendored `gpui-base`

This directory starts from the complete published `gpui-base` 0.8.0 crate. DBF-279 in the upstream project DBFlux introduced local cursor and rectangular-selection patches.

- Upstream: [`gpui-base` 0.8.0 on crates.io](https://crates.io/crates/gpui-base/0.8.0), from the crates.io registry archive `gpui-base-0.8.0.crate`.
- License: Apache-2.0; see `LICENSE-APACHE` and the published `Cargo.toml`.
- Archive SHA-256: `d5cd7de73d5b2d3d18b94a928abf343922091fa77bc472f77b7d2e7e8b1823a7` (the checksum the crates.io index records for 0.8.0).

## Local patch list

- `patches/b01-cursor-shape.patch` — `src/input/base/mod.rs`, `src/input/mod.rs` and `src/input/base/state.rs` expose the per-input `InputCursorShape`, its getter and its notifying setter. The default is `Bar`.
- `patches/b02-columnar-selection.patch` — `set_columnar_selection(anchor, head, cx)` delegates to the Alt-drag display-row block builder, retaining UTF-8 clipping and selecting the head row as active. Block columns count Unicode scalars within each wrapped display row, not byte offsets; tabs and wide or combining graphemes are not visual-cell-perfect. The block head row becomes active without discarding the other selections.
- `patches/b03-selected-nonempty-ranges.patch` — `selected_nonempty_ranges()` returns ordered, nonempty fragments for selected-query execution.
- `patches/b04-visual-caret.patch` — `set_visual_caret` holds a presentation-only active caret offset tied to the current selection; native selection changes, mouse navigation, blur and IME composition invalidate it without changing selected bytes or the IME caret. The active caret and cursor-follow scroll use that offset while the selection matches.
- `patches/b05-edit-anchors.patch` — `src/input/base/state.rs`: editor-owned opaque edit anchors at UTF-8 byte boundaries, with process-wide unique handles and left/right insertion affinity. Accepted replacements transform anchors in application order; positions inside replaced or deleted content collapse to the replacement start regardless of affinity, while anchors at the replaced range end shift by the edit delta. Undo/redo replay edits rather than restoring deleted interior positions. Full `set_value` resets and mask-driven whole-text rewrites invalidate anchors.
- `patches/b08-block-caret.patch` — `src/input/base/element.rs`: block geometry from shaped advances (with soft-wrap boundary affinity matching layout), space-width fallback, right-edge clamp using the painted block width, and contrasting foreground for simple ASCII glyphs; retain the existing blink, scroll and IME paths. The foreground is reshaped as a single character using the current window font, so ligatures, contextual shaping, syntax-specific font substitutions, combining clusters and colored emoji are not inverted. Unsupported non-ASCII glyphs use a translucent block so the original glyph remains visible rather than being covered by an opaque caret. ASCII ligatures and contextual shaping can still differ from the reshaped foreground; the block is not a general glyph-color inversion. When the buffer is empty, placeholder glyphs are never repainted as buffer text inside the block.

- `patches/b06-edit-groups.patch` — `src/input/base/undo_manager.rs` and `src/input/base/state.rs`: public editor-owned `begin_edit_group(id)` / `end_edit_group(id)` combine adjacent committed edits with the same ID across edit intents, without nesting an outer native IME transaction. A different ID or explicit end creates an undo boundary. The group's first batch always starts a new undo entry (so a reused ID after undo stays separate); once the active group owns that entry, later batches join it even after a selection move such as `set_selected_range`, which otherwise breaks coalescing. The group snapshots selections at begin, so undo restores the original caret even when a caller selects a range before replacing it; closure snapshots the final selection for redo only when the closing group owns the last undo entry. Ungrouped edits and the undo selection are unchanged. The snapshot belongs only to the first committed batch and is discarded when the group closes without edits. Begin/end return false when another group or a native composition is outstanding; the caller must retry after composition commit and end its own group on blur. `request_end_edit_group(id)` returns `Closed`, `Pending`, or `NotOwner`; a pending exact-ID closure blocks new groups until native commit/unmark/cancel clears the mark and transaction. `set_value` clears the request. Multiline native commit, empty-preedit cancellation, and undo/redo (even without history) also release pending closure; undo/redo cancel the native mark. Entering readonly synchronously commits the already-displayed preedit and closes its pending exact-ID group before rejecting further platform edits; late replacements cannot be accepted. This favors preserving visible text and its undo history over waiting for a platform commit that readonly would reject. A late unmark cannot close a later editor group, but native callbacks have no platform attribution: a stale unmark can still prematurely commit that group's active composition.

- `patches/b07-active-composition.patch` — `src/input/base/state.rs`: public readonly `has_active_composition()` reports only whether native text is currently marked. Native preedit `replace_and_mark_text_in_range` notifies without emitting `Change`; committed insertion emits `Change`. Unmark emits one `Change` only when marked preedit remains, so an unmark-only commit reaches subscribers without duplicating the insertion commit event. The boolean cannot identify a late stale unmark from an earlier composition because native callbacks carry no composition token; this is an accepted limitation.

The `state.rs` tests also cover a test-local outer undo bracket around programmatic deletion and native typing or IME composition; those older brackets are regression evidence rather than the public editor-owned grouping API.

- `patches/b09-statement-gutter.patch` — `src/input/base/state.rs` and `src/input/base/element.rs`: statement gutter. Public `GutterStatements` (statement byte ranges, a `GutterStatementStyle`, and an `on_run` callback) is installed with `set_gutter_statements` and shows only while line numbers do. Layout widens the line-number gutter by a run-marker slot before the numbers and a gap plus bar after them. Each prepaint marks the first visible row of every statement with a clickable play marker (stops propagation, calls `on_run` with the statement's range), and the statement containing the cursor (its range plus a trailing `;`) gets the statement fill in the gutter beside its rows, the bar beside them, and its line numbers in the statement colour, the cursor row in bold with a stronger fill. The text area of the statement keeps the editor background and the regular active-line colour. Ranges are the owner's responsibility after edits; offsets past the buffer are clamped.
- `patches/b10-selection-occurrences.patch` — `src/input/base/element.rs`: selection occurrence highlight. `selection_occurrences` returns the byte ranges of `needle` in `haystack`, shifted by `base_offset` and excluding the `selected` range, from exact, case-sensitive `match_indices`, and returns nothing for a needle that contains a newline or is whitespace only. `layout_selection_occurrences` runs in prepaint and returns nothing when the input is not a code editor, is masked, has the search session open, or is not focused; it slices `visible_range_offset` as the haystack, so the scan is bounded by the visible lines and needs no debounce and no match cap, and maps each range through `layout_match_range`, the path builder the search matches use. The paths are painted with `secondary_selection`, the selection colour with its saturation lowered to 0.1, before the selection paths and only while the window is active, so the selection stays on top. Covered by `selection_occurrences_skip_selection_and_offset_by_base`.
- `patches/b11-search-moves-cursor.patch` — `src/input/base/state.rs` and `src/input/editor/search.rs`: public `set_search_moves_cursor(bool)`, disabled by default. While enabled, `next_search_match` / `previous_search_match` choose the match relative to the cursor (the first match starting after it, or the last starting before it, wrapping around the buffer), make it current and collapse the selection onto its start, and a changed query (`set_search_query`) starts at the first match at or after the cursor. `SearchMatcher` gains the public `select_from`, `select_next_after` and `select_previous_before` that implement this by UTF-8 byte start. Disabled, navigation keeps the upstream order-based behaviour and never moves the selection.
- `patches/b12-line-breaks.patch` — `src/input/base/state.rs`: public builder `line_breaks(bool)`, enabled by default. Disabled, a multi-line mode stays on one line: `Enter` and `Shift+Enter` insert no line break (they still emit `PressEnter`), and `\n` / `\r` are dropped from typed, pasted and programmatically set text through the same normalization a single-line input uses. DataTab disables it for the one-row completion editors (filter bar, query builder, console), which need the code editor's completion while showing a single row. A value given to `default_value` before `line_breaks(false)` in the builder chain is not rewritten.
- `patches/b17-markdown-test-fixture.patch` — `src/text/text_view.rs`: the stateless Markdown parser convergence regression uses a deterministic, resource-free fixture over 4 KiB to retain asynchronous parsing. The README fixture triggered unrelated embedded-content load notifications and inflated the root render count; the test still rebuilds its parser callback on each render and requires at most two renders.
- `patches/b13-focus-trap-forwarding.patch` — `FocusTrapContainer` in `src/focus_trap.rs` forwards `frame_node` and `frame_text` to its wrapped element. This keeps modal backdrops visible to the frame observer. Covered by `a_backdrop_click_cancels` in `crates/bolt/src/modals/modal.rs`.
- `patches/b14-resizable-first-frame.patch` — `src/resizable/panel.rs`: a group that has not been measured yet, and whose panels are all non-fixed and have a nonzero initial size, lays those panels out from a zero basis with grow factors equal to their initial sizes. The first frame then splits the container in the ratio `adjust_to_container_size` settles on, instead of painting the panels at their raw initial sizes with the rest of the container empty for one frame. Upstream flashed that frame each time such a group appeared, for example when the SQL editor shows its results pane. A fixed panel disables ratio layout for the group so its first frame respects its fixed size. Covered by `sized_panels_fill_the_container_on_the_first_frame`.
- `patches/b16-single-line-decorations.patch` — `src/input/base/kind.rs`, `src/input/editor/decorations.rs` and `src/input/mod.rs`: host text decorations for single-line fields. `InputMode` keeps a `FieldExtras` (exported) holding the same `DecorationCollections` the code editor uses, exposes it through `InputExtras::decoration_layers`, slides it in `adjust_annotations` and clears it in `reset_annotations` (a mask pattern rewriting the text). `InputBaseState<InputMode>` gains `create_decorations_collection`, with the editor's contract: UTF-8 byte ranges, edits transform them, typing at an edge does not grow them, and they are not drawn while masked (the shared non-editor path in `highlight_lines` already composes `decoration_layers` when unmasked). `TextDecorationCollection` keeps its public shape and now addresses either an editor or a field through a private owner enum. Geometric `RangeDecoration`s stay editor-only. Upstream had no host range styles for a single-line input, so an application could only color text in a field it was not editing. Covered by `single_line_decorations_style_runs_while_editing_and_follow_edits`, `single_line_decorations_are_not_drawn_while_masked` and `single_line_field_without_decorations_keeps_plain_runs` in `src/input/base/element.rs`.
- `patches/b18-tab-cycles-completion.patch` — With the completion menu open, Tab replaces the word with the highlighted item. Further Tab or Shift+Tab steps forward or back and wraps. The arrows follow the cycle once it starts. Enter or typing keeps the item. Escape restores the typed word without adding history. B6 groups the cycle into one undo step with `COMPLETION_PREVIEW_GROUP`. C9 installs the highlighted-item reader with `set_completion_selection_reader`. With the menu closed, Tab and Shift+Tab retain their indentation behavior.
- `patches/b19-search-reversed.patch` — `set_search_reversed(bool)` sets the search direction and `search_reversed()` exposes it to C10. The first-party test is `question_mark_searches_backward`.
- `patches/b20-caret-placed-event.patch` — A plain left press without Shift emits `InputPointerEvent::CaretPlaced`. The separate enum preserves exhaustive matches on `InputEvent`. The first-party test is `click_in_normal_mode_only_moves_the_cursor`.

- `patches/k01-scroll-bounce-default.patch` — `ScrollBounce::enabled_by_default` in `src/scroll_bounce.rs` enables bounce only on iOS and Android. Scroll areas and editor inputs keep the 0.7.3 macOS default (row 6).

## Tests

The vendored tests require the non-optional gpui-fast development stack. Skip the vendored tests throughout the GPUI update. Use first-party tests and the following UI checks. Run the UI checks in I2 and later.

- **B8 (not yet run).** Enable Vim and place the Normal-mode block caret on a character in `select a;`. Verify it covers one character and the glyph remains readable. At the end of a long line, verify the block stays inside the right edge.
- **B10 (not yet run).** In the focused editor, select the first `id` in `select id from t where id = 1`. Verify the other `id` has a faint highlight.
- **B14 (not yet run).** Run a query. Take the first screenshot after `results-header` appears. The editor and results must split the container without an empty area.

B18's vendored tests in `src/input/base/state.rs` use a fake menu:

- `tab_cycles_completion_items_in_place_and_wraps`
- `shift_tab_first_previews_the_last_item`
- `arrows_follow_an_active_tab_cycle`
- `enter_keeps_the_previewed_item_as_one_undo_step`
- `typing_after_tab_keeps_the_item_and_closes_the_menu`
- `escape_restores_the_typed_word_without_history`
- `undo_during_a_tab_cycle_restores_the_typed_word`
- `tab_cycle_resolves_text_edit_and_insert_text_items`
- `clicking_an_item_during_a_tab_cycle_is_one_undo_step`
- `tab_and_shift_tab_indent_while_the_menu_is_closed`

Step 3 of #558 adds three first-party tests in `crates/datatab_ui_document/src/code/vim/tests.rs` for B18 and C9 with the real menu:

- `tab_cycle_through_the_real_menu_writes_and_steps_back`
- `tab_cycle_through_the_real_menu_escape_restores_the_word`
- `tab_cycle_through_the_real_menu_undoes_in_one_step`

## Dropped on the move to 0.8.0

- B15. Upstream uses `Duration::mul_f64` for motion and presence durations (#3590).
- B13 accessibility forwarding. Upstream forwards `a11y_role`, `write_a11y_info` and `a11y_synthetic_children` in the focus trap (#3443).

## Dropped on the move to 0.7.3

These local changes are no longer carried because 0.7.3 ships the same behavior:

- `src/input/editor/search.rs`: `Search` and `Replace` propagate when the input is not searchable.
- `src/input/base/state.rs`: extending a selection up or down keeps the remembered column (#1015). Upstream's `vertical_selection_target` and `select_all_cursors_to_with_affinity` do this with display rows and line-end affinity; the local `visual_caret` invalidation was re-added to `select_all_cursors_to_with_affinity`. `test_select_up_down_keeps_column` stays as the regression test.
- `src/input/editor/display_map/text_wrapper.rs` and `src/text/inline_flow.rs`: the `IndentAdjustment::SameIndent` argument added while the crate was at 0.6.1 on gpui-pre 0.3.9.

## Refresh

From the repository root, set `H` to the resource-limit wrapper you build with (or leave it empty) and run
`$H vendor/gpui-base/refresh.sh <version> <sha256>`. Use the version's checksum from the crates.io index. The checksum for the current version is recorded above.
The script verifies the archive before replacing the crate and applies these files from `patches/` in order:

1. `b01-cursor-shape.patch`
2. `b02-columnar-selection.patch`
3. `b03-selected-nonempty-ranges.patch`
4. `b04-visual-caret.patch`
5. `b05-edit-anchors.patch`
6. `b06-edit-groups.patch`
7. `b08-block-caret.patch`
8. `b09-statement-gutter.patch`
9. `b10-selection-occurrences.patch`
10. `b11-search-moves-cursor.patch`
11. `b12-line-breaks.patch`
12. `b13-focus-trap-forwarding.patch`
13. `b14-resizable-first-frame.patch`
14. `b16-single-line-decorations.patch`
15. `b17-markdown-test-fixture.patch`
16. `b18-tab-cycles-completion.patch`
17. `b19-search-reversed.patch`
18. `b20-caret-placed-event.patch`
19. `k01-scroll-bounce-default.patch`
20. `b07-active-composition.patch`

After resolving a tagged `.rej`, use plain `git diff` against the tree immediately before that patch to regenerate it from the merged tree. The cutter maps describe only the versions used in #558.
Remove resolved rejects and repeat the refresh. Check `git status` for unexpected changes.
Keep the root `[patch.crates-io]` path entry. For each registry dependency that moves, run `$H cargo update -p <crate> --precise <version>`.
Run `$H cargo check -p gpui-base --locked` and the affected first-party test named above, for example `$H cargo test -p datatab_ui_document --locked question_mark_searches_backward`.
