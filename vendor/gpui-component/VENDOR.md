# Vendored `gpui-component`

This directory starts from the complete published `gpui-component` 0.8.0 crate. It is vendored so DataTab can adapt the editor's find/replace panel and the component key bindings to its keyboard-first navigation.

- Upstream: [`gpui-component` 0.8.0 on crates.io](https://crates.io/crates/gpui-component/0.8.0), from the crates.io registry archive `gpui-component-0.8.0.crate`.
- License: Apache-2.0; see `LICENSE-APACHE` and the published `Cargo.toml`.
- Archive SHA-256: `4097e161cc81e86323b439664be0cdd4f7c56148e867ed6f67fd72b966b6c2d1` (the checksum the crates.io index records for 0.8.0).

## Local patch list

Every local change is listed here with the file it touches and the behaviour it changes.

- `patches/c01-refocus-only-from-panel.patch` — `src/input/overlay.rs` and `src/input/search.rs`: when the overlay sync sees the search session close, it returns focus to the editor only if the panel's search or replace field still has focus (`SearchPanel::has_focus`). Upstream refocused the editor unconditionally, which took focus back from wherever it had moved when the session closed after focus left the panel, for example a pane move out of the find panel while a language-feature popover kept the overlay host alive. Closing from inside the panel (Escape, the close button) still returns focus to the editor. The crate's own tests never apply overlay focus (`!cfg!(test)`), so this path has no test here.
- `patches/c02-tab-leaves-find-panel.patch` — `src/input/search.rs`: `SearchPanel::cycle_focus` calls `cx.propagate()` when the replace row is hidden or the editor is not replaceable, so Tab and Shift+Tab fall through to the next key binding (DataTab's workspace pane cycle) instead of being consumed with no effect. Upstream kept Tab inside the panel even when it had a single field, which left no keyboard way out of the find panel other than Escape. With the replace row shown, Tab still moves between the search and replace fields. Covered by `tab_in_the_find_panel_cycles_panes_unless_the_replace_row_is_shown` in `crates/datatab_ui_document/src/code/vim/tests.rs`.
- `patches/c04-syntax-color-slots.patch` — `src/highlighter/registry.rs` and `src/highlighter/wasm_stub.rs`: `SyntaxColors` gains the slots `field`, `namespace`, `type.alias`, `variable.alias` and `variable.column_alias`, each with its arm in `SyntaxColors::style`. DataTab's SQL highlight query captures columns, schemas, alias qualifiers, declared table aliases and column aliases under these names, and the palette styles them. Upstream has no slot for them, so the captures fell back to their prefix (`type`, `variable`) or to no style at all. Covered by `sql_captures_give_each_identifier_its_role` in `crates/datatab_components/src/highlighting.rs` and `syntax_roles_are_styled_in_both_variants` in `crates/bolt/src/theme.rs`.
- `patches/c06-completion-width.patch` — `src/input/popovers/completion_menu.rs`: each completion response shortlists at most 32 rows with the most characters in their labels plus details, measures those rows at their natural width including popover padding, and uses the widest measured row for the menu's explicit content width. A bounded heap keeps candidate storage constant, and expensive layout calls are bounded even when prefix matches contain thousands of tables; all suggestions remain available. The shortlist is a heuristic for proportional fonts, rather than a guarantee of finding the widest row in an arbitrary list. The width is capped by `Lsp::completion_menu.max_width` and the space to the right of the caret. The virtual list measures against its previous viewport width, so relying on intrinsic sizing kept later long suggestions as narrow as an earlier short response. Measurement happens when items change, rather than on every render. DataTab sets the cap to 640 px. The vendored candidate-bound and Unicode/detail tests need gpui-fast. The first-party test is `completion_menu_fits_long_labels_and_caps_its_width` in `crates/datatab_ui_document/src/code/vim/tests.rs`.
- `patches/c07-overlay-text-style.patch` — `src/input/input.rs`: synchronize overlays under the input's text-style refinement. Completion rows are measured during synchronization, before the input container is laid out; without this scope they used the surrounding UI font rather than the editor's font and spacing, underestimating filtered table labels. Covered by `completion_menu_keeps_table_labels_visible_while_typing` in `crates/datatab_ui_document/src/code/completion_tests/mod.rs` using typed prefixes and explicit editor letter spacing to make the measurement mismatch observable in headless tests.
- `patches/c08-select-committed-value.patch` — `src/select.rs`: the trigger shows the committed selection's title rather than the item under the list cursor, so moving the cursor through a filtered search does not change the shown value until Enter. While the list is open and has rows but no highlighted row, the first match is highlighted (`highlight_first_match_if_unset`), so Enter picks a match right after a query that went from no matches to some; the list decides the highlight from the rows it last drew, which are none after an empty result. 0.7.3 itself now clears the query and resolves the committed value in the full list on every close, which the 0.6.1 copy patched locally.

- `patches/c09-completion-selection-reader.patch` — `install_action_handler` installs a reader that calls `CompletionMenu::selected_item`. B18 uses the highlighted item when Tab starts a completion cycle. Step 3 of #558 adds the three first-party real-menu tests listed in `vendor/gpui-base/VENDOR.md` to pin both halves.
- `patches/c10-find-panel-enter-reversed.patch` — When B19's `search_reversed()` is set, `on_action_enter` swaps the directions of Enter and Shift+Enter in the find panel.
- `patches/c11-enter-accept-stops-propagation.patch` — `src/input/popovers/completion_menu.rs`: stop propagation after Enter accepts a selected item, so it cannot also dispatch Execute (#564). Enter without a selected item still propagates. Pinned by `ctrl_j_and_ctrl_k_move_through_an_open_completion_menu` in `crates/datatab_ui_document/src/code/vim/tests.rs`. Upstream 0.11.0 retains the same propagation pattern, so this patch is still needed after #563.

- `patches/c12-completion-row-style.patch` — `src/input/popovers/completion_menu.rs` keeps the compact 0.7.3 completion row, adjacent detail and original popover spacing and shadow (N1). The row uses the kit highlighter hook and shared menu hover colours (N8).
- `patches/c13-find-panel-keeps-typed-query.patch` — In `src/input/overlay.rs`, a query echoed by the open panel keeps its input selection even when typing changes the viewport anchor. Opening or explicitly reactivating search still focuses the panel and selects its query.

## Dropped on the move to 0.8.0

- C3. The kit now calls `log` directly, so the cargo-machete exemption is obsolete.
- C5. Upstream exposes a completion-highlighter hook (#3496). Step b2 moves fuzzy matching to `crates/datatab_ui_document/src/completion_support.rs`.

## C1 focus check (not yet run)

Skip the vendored gpui-component tests throughout the GPUI update because they require the non-optional gpui-fast dev-dependency. I2 runs this UI check on develop first and then on the changed branch.

1. Follow “Running the app” in `docs/UI_AUTOMATION.md` for the ui-automation build, isolated XDG directories, Xvfb and time limit. Create a SQLite file in the run directory with `create table users(id integer, name text);`. Connect to it and open a SQL editor with Vim off.
2. Type `select * from users;`, press Enter and type `sel`. Use `wait_for_element` for `completion-menu`.
3. Press `ctrl-f` and wait for `search-panel`. Verify that `completion-menu` or another popover such as `hover-popover-content` is still in the tree. If none remains, report that the overlay host disappeared and C1 was not exercised.
4. Press `ctrl-h` to move focus left. Verify that `search-panel` disappears and keyboard focus is inside `sidebar-panel`. Type `j` and verify that the editor text stays unchanged. Inspect the screenshot for the sidebar focus ring and the absence of the find panel. Without C1 the editor takes focus back.

## Refresh

From the repository root, set `H` to the resource-limit wrapper you build with (or leave it empty) and run
`$H vendor/gpui-component/refresh.sh <version> <sha256>`. Use the version's checksum from the crates.io index. The checksum for the current version is recorded above.
The script verifies the archive before replacing the crate and applies these files from `patches/` in order:

1. `c01-refocus-only-from-panel.patch`
2. `c02-tab-leaves-find-panel.patch`
3. `c04-syntax-color-slots.patch`
4. `c06-completion-width.patch`
5. `c07-overlay-text-style.patch`
6. `c08-select-committed-value.patch`
7. `c09-completion-selection-reader.patch`
8. `c10-find-panel-enter-reversed.patch`
9. `c11-enter-accept-stops-propagation.patch`
10. `c12-completion-row-style.patch`
11. `c13-find-panel-keeps-typed-query.patch`

After resolving a tagged `.rej`, use plain `git diff` against the tree immediately before that patch to regenerate it from the merged tree. The cutter maps describe only the versions used in #558.
Remove resolved rejects and repeat the refresh. Check `git status` for unexpected changes.
Keep the root `[patch.crates-io]` path entry. For each registry dependency that moves, run `$H cargo update -p <crate> --precise <version>`.
Run `$H cargo check -p gpui-component --locked` and the affected first-party test named above, for example `$H cargo test -p datatab_ui_document --locked tab_in_the_find_panel_cycles_panes_unless_the_replace_row_is_shown`.
