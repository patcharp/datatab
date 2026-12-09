//! Keyboard focus in the side panel beside the grid.
//!
//! The value panel, the row inspector, a document collection's Document
//! panel and the query builder share the workspace inspector rail. Ctrl+L
//! (`Command::FocusRight`) moves the keyboard from the grid into whichever of
//! them is open, and the grid then reports `ContextId::Inspector`: J and K
//! scroll the panel, Enter edits the value panel's text, M opens the grid's
//! menu (its Toolbar entry lists the panel's buttons), and Ctrl+H or Escape
//! go back to the grid. The panels are the grid's own entities, so the grid
//! routes these keys itself and the workspace stays unaware of their kinds.
//!
//! The two query builders have keys of their own: the grid reports
//! `ContextId::QueryBuilder` or `ContextId::DocumentBuilder` (or the context
//! menu while the builder's action menu is open) and hands every key to the
//! builder, which moves its cursor over its rows and works their fields.

use super::DataGridPanel;
use crate::DataViewMode;
use datatab_app::keymap::{Command, ContextId};
use datatab_components::composites::RailOutcome;
use datatab_components::tokens::Heights;
use gpui::*;

/// One step of keyboard scrolling inside a side panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IslandScroll {
    LineUp,
    LineDown,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// Distance one line step scrolls a list without a line height of its own.
const SCROLL_LINE: Rems = Heights::ROW_COMPACT;

/// Moves `handle` by `step`, kept between the top and the end of the content.
pub(crate) fn scroll_by(handle: &ScrollHandle, step: IslandScroll, cx: &App) {
    let line = datatab_components::fonts::ui_px(cx, SCROLL_LINE);
    let offset = handle.offset();
    let max_scroll = handle.max_offset().y.max(Pixels::ZERO);
    let page = (handle.bounds().size.height - line).max(line);

    let target = match step {
        IslandScroll::LineUp => offset.y + line,
        IslandScroll::LineDown => offset.y - line,
        IslandScroll::PageUp => offset.y + page,
        IslandScroll::PageDown => offset.y - page,
        IslandScroll::Top => Pixels::ZERO,
        IslandScroll::Bottom => -max_scroll,
    };

    handle.set_offset(point(offset.x, target.max(-max_scroll).min(Pixels::ZERO)));
}

/// The side panel the keyboard is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SideIsland {
    ValuePanel,
    RowInspector,
    DocumentInspector,
    QueryBuilder,
    DocumentBuilder,
}

impl DataGridPanel {
    /// The side panel this grid shows in the inspector rail, if any.
    fn open_side_island(&self, cx: &App) -> Option<SideIsland> {
        if self.builder.builder_open && self.builder.builder_panel.is_some() {
            return Some(SideIsland::QueryBuilder);
        }

        if self.collection.builder.open && self.collection.builder.panel.is_some() {
            return Some(SideIsland::DocumentBuilder);
        }

        if self.inspector.value_panel_open && self.inspector.value_panel.is_some() {
            return Some(SideIsland::ValuePanel);
        }

        if !self.row_inspector_is_open() {
            return None;
        }

        if self.collection.raw.is_some() && self.is_document_collection(cx) {
            return self
                .inspector
                .document_inspector_content
                .as_ref()
                .map(|_| SideIsland::DocumentInspector);
        }

        self.inspector
            .row_inspector_content
            .as_ref()
            .map(|_| SideIsland::RowInspector)
    }

    fn side_island_focus_handle(&self, island: SideIsland, cx: &App) -> Option<FocusHandle> {
        match island {
            SideIsland::ValuePanel => self
                .inspector
                .value_panel
                .as_ref()
                .map(|panel| panel.read(cx).focus_handle().clone()),
            SideIsland::RowInspector => self
                .inspector
                .row_inspector_content
                .as_ref()
                .map(|content| content.focus_handle(cx)),
            SideIsland::DocumentInspector => self
                .inspector
                .document_inspector_content
                .as_ref()
                .map(|content| content.focus_handle(cx)),
            SideIsland::QueryBuilder => self
                .builder
                .builder_panel
                .as_ref()
                .and_then(|panel| panel.read(cx).focus_handle.clone()),
            SideIsland::DocumentBuilder => self
                .collection
                .builder
                .panel
                .as_ref()
                .map(|panel| panel.read(cx).focus_handle(cx)),
        }
    }

    /// The side panel holding the keyboard, while it is still open. A builder
    /// whose text field has the keyboard counts even when a pointer focused
    /// it, without Ctrl+L entering the rail first (#642).
    pub(super) fn focused_side_island(&self, cx: &App) -> Option<SideIsland> {
        if let Some(island) = self
            .focus
            .side_island
            .filter(|island| self.open_side_island(cx) == Some(*island))
        {
            return Some(island);
        }

        let island = self.open_side_island(cx)?;
        let builder_focused = match island {
            SideIsland::QueryBuilder => self.builder.builder_panel.as_ref().is_some_and(|panel| {
                let panel = panel.read(cx);
                panel.text_input_has_focus() || panel.rail_has_focus()
            }),
            SideIsland::DocumentBuilder => {
                self.collection.builder.panel.as_ref().is_some_and(|panel| {
                    let panel = panel.read(cx);
                    panel.text_input_has_focus() || panel.rail_has_focus()
                })
            }
            _ => false,
        };

        builder_focused.then_some(island)
    }

    /// The context a builder rail holding the keyboard reports, or `None`
    /// when the keyboard is in another side panel or none.
    pub(super) fn builder_rail_context(&self, cx: &App) -> Option<ContextId> {
        match self.focused_side_island(cx)? {
            SideIsland::QueryBuilder => {
                let panel = self.builder.builder_panel.as_ref()?.read(cx);
                Some(if panel.keyboard_menu_is_open() {
                    ContextId::ContextMenu
                } else {
                    ContextId::QueryBuilder
                })
            }
            SideIsland::DocumentBuilder => {
                let panel = self.collection.builder.panel.as_ref()?.read(cx);
                Some(if panel.keyboard_menu_is_open() {
                    ContextId::ContextMenu
                } else {
                    ContextId::DocumentBuilder
                })
            }
            _ => None,
        }
    }

    /// Whether the keyboard is in the document builder rail.
    pub(super) fn keyboard_in_document_builder(&self, cx: &App) -> bool {
        self.focused_side_island(cx) == Some(SideIsland::DocumentBuilder)
    }

    /// Hands a key to the builder rail holding the keyboard. `None` when
    /// the keyboard is in another side panel.
    fn dispatch_builder_rail_command(
        &mut self,
        island: SideIsland,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        if cmd == Command::FocusLeft {
            self.leave_side_island(window, cx);
            return Some(true);
        }

        let outcome = match island {
            SideIsland::QueryBuilder => self
                .builder
                .builder_panel
                .clone()?
                .update(cx, |panel, cx| panel.keyboard_command(cmd, window, cx)),
            SideIsland::DocumentBuilder => self
                .collection
                .builder
                .panel
                .clone()?
                .update(cx, |panel, cx| panel.keyboard_command(cmd, window, cx)),
            _ => return None,
        };

        match outcome {
            RailOutcome::Handled => Some(true),
            RailOutcome::Leave => {
                self.leave_side_island(window, cx);
                Some(true)
            }
            RailOutcome::Unhandled if cmd == Command::FocusRight => Some(true),
            RailOutcome::Unhandled => None,
        }
    }

    /// Moves the keyboard into the open side panel (`Command::FocusRight`).
    /// Returns false, leaving focus where it is, when no panel is open.
    pub(super) fn enter_side_island(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(island) = self.open_side_island(cx) else {
            return false;
        };

        let Some(handle) = self.side_island_focus_handle(island, cx) else {
            return false;
        };

        handle.focus(window, cx);
        self.focus.side_island = Some(island);

        // A click elsewhere, Tab or a pane move takes the keyboard out of the
        // panel without passing through the grid; the panel's context must
        // not outlive it.
        self.focus._side_island_blur =
            Some(
                cx.on_focus_out(&handle, window, |this, _event, _window, cx| {
                    this.focus.side_island = None;
                    cx.notify();
                }),
            );

        cx.notify();
        true
    }

    /// Hands the keyboard back from the side panel to the grid.
    fn leave_side_island(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.side_island = None;
        self.focus._side_island_blur = None;

        let is_document_view = self.view_config.mode == DataViewMode::Document;
        self.restore_focus_after_context_menu(is_document_view, window, cx);
        cx.notify();
    }

    /// Handles the Inspector keys while the keyboard is in a side panel.
    /// Returns `None` for a command the panel does not take, which then runs
    /// as it would from the grid.
    pub(super) fn dispatch_side_island_command(
        &mut self,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let Some(island) = self.focused_side_island(cx) else {
            self.focus.side_island = None;
            self.focus._side_island_blur = None;
            return None;
        };

        if matches!(
            island,
            SideIsland::QueryBuilder | SideIsland::DocumentBuilder
        ) {
            return self.dispatch_builder_rail_command(island, cmd, window, cx);
        }

        let scroll = match cmd {
            Command::SelectNext => Some(IslandScroll::LineDown),
            Command::SelectPrev => Some(IslandScroll::LineUp),
            Command::PageDown => Some(IslandScroll::PageDown),
            Command::PageUp => Some(IslandScroll::PageUp),
            Command::SelectFirst => Some(IslandScroll::Top),
            Command::SelectLast => Some(IslandScroll::Bottom),
            _ => None,
        };

        if let Some(step) = scroll {
            self.scroll_side_island(island, step, cx);
            return Some(true);
        }

        match cmd {
            Command::FocusLeft => {
                self.leave_side_island(window, cx);
                Some(true)
            }
            Command::Cancel => {
                let editing_value = island == SideIsland::ValuePanel
                    && self
                        .inspector
                        .value_panel
                        .as_ref()
                        .is_some_and(|panel| panel.read(cx).editor_has_focus());

                match self.inspector.value_panel.clone() {
                    Some(panel) if editing_value => {
                        panel.update(cx, |panel, cx| panel.leave_editor(window, cx));
                    }
                    _ => self.leave_side_island(window, cx),
                }
                Some(true)
            }
            Command::FocusRight => Some(true),
            // The grid's menu takes the keyboard out of the panel; its
            // Toolbar entry lists the panel's buttons.
            Command::OpenContextMenu => {
                self.focus.side_island = None;
                self.focus._side_island_blur = None;
                None
            }
            Command::Execute => {
                if island == SideIsland::ValuePanel
                    && let Some(panel) = self.inspector.value_panel.clone()
                {
                    panel.update(cx, |panel, cx| panel.focus_editor(window, cx));
                }
                Some(true)
            }
            _ => None,
        }
    }

    fn scroll_side_island(&self, island: SideIsland, step: IslandScroll, cx: &mut Context<Self>) {
        match island {
            SideIsland::ValuePanel => {
                if let Some(panel) = &self.inspector.value_panel {
                    panel.update(cx, |panel, cx| panel.scroll(step, cx));
                }
            }
            SideIsland::RowInspector => {
                if let Some(content) = &self.inspector.row_inspector_content {
                    content.update(cx, |content, cx| content.scroll(step, cx));
                }
            }
            SideIsland::DocumentInspector => {
                if let Some(content) = &self.inspector.document_inspector_content {
                    content.update(cx, |content, cx| content.scroll(step, cx));
                }
            }
            // The builder rails move a cursor instead.
            SideIsland::QueryBuilder | SideIsland::DocumentBuilder => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::documents::builder::tests::StubDocumentConnection;
    use super::super::tests::rail_keys::{context, host_in_rail, keys, leave_field};
    use super::super::tests::register_stub_connection;
    use crate::data_grid_panel::{DataGridPanel, DataSource};
    use crate::keyboard_test_support::init_keyboard_runtime;
    use crate::query_builder::QueryBuilderPanel;
    use datatab_app::keymap::ContextId;
    use datatab_core::{CollectionRef, DatabaseCategory, DocumentFeatures, FilterNode, Pagination};
    use gpui::{
        AppContext as _, Entity, Focusable as _, Modifiers, MouseButton, TestAppContext,
        VisualTestContext,
    };
    use std::sync::Arc;

    /// A pointer click as the app sees it: a mouse-down frame, then the
    /// mouse-up that runs the button's click handler.
    fn click(window: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>) {
        window.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
        window.run_until_parked();
        window.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
        window.run_until_parked();
    }

    /// A click during which focus moves elsewhere between the press and the
    /// release, as it can in the app when a control takes the keyboard after
    /// the press has already put the rail cursor where the click landed.
    fn click_while_focus_leaves(
        window: &mut VisualTestContext,
        position: gpui::Point<gpui::Pixels>,
        away: &gpui::FocusHandle,
    ) {
        window.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
        window.run_until_parked();
        window.update(|window, cx| away.focus(window, cx));
        window.run_until_parked();
        window.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
        window.run_until_parked();
    }

    fn document_grid(cx: &mut TestAppContext) -> (Entity<DataGridPanel>, &mut VisualTestContext) {
        init_keyboard_runtime(cx);
        let (app_state, profile_id) = register_stub_connection(
            cx,
            Arc::new(StubDocumentConnection::new(
                DatabaseCategory::Document,
                DocumentFeatures::QUERY_SLOTS | DocumentFeatures::VISUAL_BUILDER,
                true,
            )),
        );

        let host = host_in_rail(cx, move |window, cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: CollectionRef::new("shop", "orders"),
                pagination: Pagination::default(),
                total_docs: None,
            };
            cx.new(|cx| DataGridPanel::new_internal(source, app_state, vec![], window, cx))
        });
        host.1.update(|window, _| window.activate_window());
        host
    }

    fn document_builder(
        grid: &Entity<DataGridPanel>,
        window: &mut VisualTestContext,
    ) -> Entity<crate::document_builder::DocumentBuilderPanel> {
        window.update(|_, cx| {
            grid.read(cx)
                .collection
                .builder
                .panel
                .clone()
                .expect("the document builder is open")
        })
    }

    fn query_builder(
        grid: &Entity<DataGridPanel>,
        window: &mut VisualTestContext,
    ) -> Entity<QueryBuilderPanel> {
        window.update(|_, cx| {
            grid.read(cx)
                .builder
                .builder_panel
                .clone()
                .expect("the query builder is open")
        })
    }

    /// Node id of the last predicate in the WHERE tree.
    fn last_predicate_id(panel: &QueryBuilderPanel) -> u64 {
        match panel.current_spec.filter.as_ref() {
            Some(FilterNode::Group { children, .. }) => match children.last() {
                Some(FilterNode::Predicate(predicate)) => predicate.node_id,
                _ => panic!("the filter tree ends with a predicate"),
            },
            _ => panic!("the filter tree exists"),
        }
    }

    /// Columns of the WHERE predicates, in tree order.
    fn predicate_columns(panel: &QueryBuilderPanel) -> Vec<String> {
        match panel.current_spec.filter.as_ref() {
            Some(FilterNode::Group { children, .. }) => children
                .iter()
                .filter_map(|child| match child {
                    FilterNode::Predicate(predicate) => Some(predicate.column.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Clicking "+ Condition" leaves the keyboard in the document builder, so
    /// `m` opens the builder's menu instead of the results menu that holds
    /// "Delete document".
    #[gpui::test]
    fn adding_a_condition_keeps_the_document_builder_keys(cx: &mut TestAppContext) {
        let (grid, window) = document_grid(cx);
        window.update(|window, cx| {
            grid.update(cx, |grid, cx| grid.open_document_builder(window, cx));
        });
        window.run_until_parked();

        let builder = document_builder(&grid, window);
        let root = window.update(|_, cx| builder.read(cx).draft().filter.id);
        let add = window
            .debug_bounds(format!("doc-builder-add-condition-{root}").leak())
            .expect("the root group draws its + Condition button");
        let away = window.update(|_, cx| {
            grid.read(cx)
                .filter_bar
                .filter_input
                .read(cx)
                .focus_handle(cx)
        });
        click_while_focus_leaves(window, add.center(), &away);

        assert_eq!(
            window.update(|_, cx| builder.read(cx).draft().condition_count()),
            1,
            "the button adds the condition"
        );
        assert_eq!(
            context(&grid, window),
            ContextId::DocumentBuilder,
            "adding a condition keeps the builder's key context"
        );

        keys(window, "m");

        assert!(
            window.update(|_, cx| builder.read(cx).keyboard_menu_is_open()),
            "m opens the document builder's menu"
        );
        assert!(
            window.update(|_, cx| grid.read(cx).context_menu.is_none()),
            "m must not open the results menu with its Delete document entry"
        );
    }

    /// Clicking "+ Filter" on an empty query builder leaves the keyboard in
    /// the builder, so the grid's results menu does not take its keys.
    #[gpui::test]
    fn clicking_add_filter_keeps_the_query_builder_keys(cx: &mut TestAppContext) {
        let (grid, window) = document_grid(cx);
        window.update(|window, cx| {
            grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
        });
        window.run_until_parked();

        let add = window
            .debug_bounds("qb-add-first-pred")
            .expect("the empty filter card draws its + Filter button");
        let away = window.update(|_, cx| {
            grid.read(cx)
                .filter_bar
                .filter_input
                .read(cx)
                .focus_handle(cx)
        });
        click_while_focus_leaves(window, add.center(), &away);

        assert_eq!(
            context(&grid, window),
            ContextId::QueryBuilder,
            "clicking + Filter keeps the builder's key context"
        );

        let builder = query_builder(&grid, window);
        leave_field(&builder, window);
        keys(window, "m");

        assert!(
            window.update(|_, cx| builder.read(cx).keyboard_menu_is_open()),
            "m opens the query builder's menu"
        );
        assert!(
            window.update(|_, cx| grid.read(cx).context_menu.is_none()),
            "m must not open the results menu with its Delete row entry"
        );
    }

    /// With a filter present, clicking "+ Filter" while focus leaves for the
    /// filter bar still puts the keyboard in the new filter's column field.
    #[gpui::test]
    fn clicking_add_filter_with_a_filter_moves_the_keyboard_to_the_new_one(
        cx: &mut TestAppContext,
    ) {
        use gpui::Focusable as _;

        let (grid, window) = document_grid(cx);
        window.update(|window, cx| {
            grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
        });
        window.run_until_parked();
        keys(window, "ctrl-l j a");
        let builder = query_builder(&grid, window);
        let first_id = window.update(|_, cx| last_predicate_id(builder.read(cx)));

        let add = window
            .debug_bounds("qb-grp-add-pred")
            .expect("the root filter group draws its + Filter link");
        let away = window.update(|_, cx| {
            grid.read(cx)
                .filter_bar
                .filter_input
                .read(cx)
                .focus_handle(cx)
        });
        click_while_focus_leaves(window, add.center(), &away);

        let second_id = window.update(|_, cx| last_predicate_id(builder.read(cx)));
        assert_ne!(second_id, first_id, "+ Filter adds a second filter");
        assert!(
            window.update(|window, cx| {
                builder
                    .read(cx)
                    .predicate_column_input_states
                    .get(&second_id)
                    .is_some_and(|state| state.read(cx).focus_handle(cx).is_focused(window))
            }),
            "the keyboard moves to the new filter's column field"
        );
        assert_eq!(context(&grid, window), ContextId::QueryBuilder);
    }

    #[gpui::test]
    fn clicking_the_results_grid_after_ctrl_l_returns_to_results(cx: &mut TestAppContext) {
        let (grid, window) = document_grid(cx);
        window.update(|window, cx| {
            grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
        });
        window.run_until_parked();
        keys(window, "ctrl-l");
        assert_eq!(context(&grid, window), ContextId::QueryBuilder);

        click(window, gpui::point(gpui::px(80.0), gpui::px(260.0)));

        assert_eq!(
            context(&grid, window),
            ContextId::Results,
            "clicking the results grid gives the grid its keys back"
        );
    }

    /// "+ Filter" moves the rail cursor onto the condition it adds.
    #[gpui::test]
    fn adding_a_filter_moves_the_cursor_onto_it(cx: &mut TestAppContext) {
        let (grid, window) = document_grid(cx);
        window.update(|window, cx| {
            grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
        });
        window.run_until_parked();

        keys(window, "ctrl-l j a");
        let builder = query_builder(&grid, window);
        // A puts the keyboard in the new column field; give it back to the rail.
        leave_field(&builder, window);

        // The rail's "+ Filter" field of the root AND/OR row: back up from the
        // condition A added, then work that field.
        keys(window, "k l enter");

        let new_id = window.update(
            |_, cx| match builder.read(cx).current_spec.filter.as_ref() {
                Some(FilterNode::Group { children, .. }) => match children.last() {
                    Some(FilterNode::Predicate(predicate)) => predicate.node_id,
                    _ => panic!("+ Filter appends a condition"),
                },
                _ => panic!("the filter tree exists"),
            },
        );
        let cursor = window.update(|_, cx| {
            builder
                .read(cx)
                .rail
                .cursor_row()
                .map(|row| row.to_string())
        });

        assert_eq!(
            cursor.as_deref(),
            Some(format!("where-predicate-{new_id}").as_str()),
            "the cursor moves from the AND/OR row onto the new filter"
        );
    }

    /// Clicking "+ Filter" from a focused column field moves the keyboard to
    /// the new filter's first field, so typing fills the new filter instead of
    /// the one the keyboard was in.
    #[gpui::test]
    fn adding_a_filter_from_a_column_field_moves_the_keyboard_to_the_new_one(
        cx: &mut TestAppContext,
    ) {
        use gpui::Focusable as _;

        let (grid, window) = document_grid(cx);
        window.update(|window, cx| {
            grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
        });
        window.run_until_parked();

        keys(window, "ctrl-l j a");
        let builder = query_builder(&grid, window);
        let first_id = window.update(|_, cx| last_predicate_id(builder.read(cx)));
        let first_column = window
            .update(|_, cx| {
                builder
                    .read(cx)
                    .predicate_column_input_states
                    .get(&first_id)
                    .cloned()
            })
            .expect("the first filter draws its column field");

        window.update(|window, cx| {
            window.activate_window();
            first_column.update(cx, |state, cx| state.focus(window, cx));
        });
        window.run_until_parked();
        assert!(
            window
                .update(|window, cx| { first_column.read(cx).focus_handle(cx).is_focused(window) }),
            "the first filter's column field holds the keyboard"
        );

        let add = window
            .debug_bounds("qb-grp-add-pred")
            .expect("the root filter group draws its + Filter link");
        click(window, add.center());

        let second_id = window.update(|_, cx| last_predicate_id(builder.read(cx)));
        assert_ne!(second_id, first_id, "+ Filter adds a second filter");
        let (new_focused, old_focused) = window.update(|window, cx| {
            let panel = builder.read(cx);
            (
                panel
                    .predicate_column_input_states
                    .get(&second_id)
                    .is_some_and(|state| state.read(cx).focus_handle(cx).is_focused(window)),
                first_column.read(cx).focus_handle(cx).is_focused(window),
            )
        });
        assert!(
            new_focused,
            "the keyboard moves to the new filter's column field"
        );
        assert!(
            !old_focused,
            "the keyboard leaves the first filter's column field"
        );

        window.simulate_input("total");
        window.run_until_parked();
        assert_eq!(
            window.update(|_, cx| predicate_columns(builder.read(cx))),
            vec![String::new(), "total".to_string()],
            "typing fills the new filter, not the first one"
        );
    }

    /// A adds a filter from the rail and puts the keyboard in its column field.
    #[gpui::test]
    fn adding_a_filter_by_key_puts_the_keyboard_in_its_column_field(cx: &mut TestAppContext) {
        use gpui::Focusable as _;

        let (grid, window) = document_grid(cx);
        window.update(|window, cx| {
            grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
        });
        window.run_until_parked();

        keys(window, "ctrl-l j a");
        let builder = query_builder(&grid, window);
        let id = window.update(|_, cx| last_predicate_id(builder.read(cx)));
        let focused = window.update(|window, cx| {
            builder
                .read(cx)
                .predicate_column_input_states
                .get(&id)
                .is_some_and(|state| state.read(cx).focus_handle(cx).is_focused(window))
        });

        assert!(
            focused,
            "A moves the keyboard into the new filter's column field"
        );
    }
}
