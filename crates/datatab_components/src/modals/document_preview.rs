use crate::actions::SaveEdit;
use crate::components::json_editor_view::{self, JsonEditorView};
use crate::icons::AppIcon;
use crate::modals::Modal;
use crate::tokens::ResultMetrics;
use crate::vim::{VimBinding, VimHost};
use datatab_core::keymap_types::{Command, ContextId};
use gpui::*;
use gpui_component::input::EditorState;

/// Sentinel value for `doc_index` when opening the modal in insert (new document) mode.
/// When the modal saves with this index, the handler should call `insert_document` instead
/// of `update_document`.
pub const DOC_INDEX_NEW: usize = usize::MAX;

/// Preferred card height of the document dialog.
const DIALOG_HEIGHT: Pixels = px(700.0);
/// Preferred card width of the document dialog.
const DIALOG_WIDTH: Pixels = px(1000.0);
/// Share of the data panel the dialog may take, leaving a margin on each side.
const DIALOG_AREA_FRACTION: f32 = 0.95;
/// Preferred distance from the top of the data panel the dialog is anchored
/// at; a short panel gives this space up before the card shrinks.
const DIALOG_TOP_OFFSET: Pixels = px(60.0);
/// The editor shrinks to whatever height is left before it scrolls; the
/// preferred layout on a tall panel is what gives it its size.
const MIN_EDITOR_HEIGHT: Pixels = px(0.0);

/// Event emitted when the modal editor saves a document.
#[derive(Clone)]
pub struct DocumentPreviewSaveEvent {
    pub doc_index: usize,
    pub document_json: String,
}

/// Event emitted when the document preview modal is closed.
#[derive(Clone)]
pub struct DocumentPreviewClosedEvent;

/// Modal editor for viewing and editing full MongoDB documents.
pub struct DocumentPreviewModal {
    visible: bool,
    doc_index: usize,
    input: Entity<EditorState>,
    focus_handle: FocusHandle,
    validation_error: Option<String>,
    vim: VimBinding,
    /// Re-renders on every edit so the JSON status line follows the text.
    _input_observation: Subscription,
}

impl DocumentPreviewModal {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // soft_wrap defaults to true in 0.6.1, so the old explicit builder is gone.
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
        });
        let input_observation = cx.observe(&input, |_, _, cx| cx.notify());
        let vim = VimBinding::new(input.clone(), window, cx);

        let mut modal = Self {
            visible: false,
            doc_index: 0,
            input,
            focus_handle: cx.focus_handle(),
            validation_error: None,
            vim,
            _input_observation: input_observation,
        };

        let input = modal.vim.input_id();
        VimBinding::follow_setting(&mut modal, input, cx);
        modal
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn open(
        &mut self,
        doc_index: usize,
        document_json: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.doc_index = doc_index;
        self.visible = true;
        self.validation_error = None;

        let formatted = json_editor_view::format_json(&document_json).unwrap_or(document_json);

        self.input.update(cx, |state, cx| {
            state.set_value(&formatted, window, cx);
            state.focus(window, cx);
        });

        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        let was_visible = self.visible;
        self.visible = false;
        self.validation_error = None;

        if was_visible {
            cx.emit(DocumentPreviewClosedEvent);
        }

        cx.notify();
    }

    fn save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value().to_string();

        if let Err(e) = json_editor_view::validate_json(&value, false) {
            self.validation_error = Some(e);
            cx.notify();
            return;
        }

        cx.emit(DocumentPreviewSaveEvent {
            doc_index: self.doc_index,
            document_json: value,
        });

        self.close(cx);
    }

    fn compact_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value().to_string();
        if let Some(compact) = json_editor_view::compact_json(&value) {
            self.input.update(cx, |state, cx| {
                state.set_value(&compact, window, cx);
            });
            self.validation_error = None;
        }
    }

    fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value().to_string();
        if let Some(formatted) = json_editor_view::format_json(&value) {
            self.input.update(cx, |state, cx| {
                state.set_value(&formatted, window, cx);
            });
            self.validation_error = None;
        }
    }

    /// The header says what the dialog does: add a new document, or preview the
    /// document at `doc_index`.
    fn title(&self) -> String {
        if self.doc_index == DOC_INDEX_NEW {
            datatab_i18n::t!("modals.document_preview.add_title")
        } else {
            datatab_i18n::t!("modals.document_preview.title")
        }
    }
}

impl VimHost for DocumentPreviewModal {
    fn vim(&self, input: EntityId) -> Option<&VimBinding> {
        self.vim.for_input(input)
    }

    fn vim_mut(&mut self, input: EntityId) -> Option<&mut VimBinding> {
        self.vim.for_input_mut(input)
    }

    /// `<leader> s` runs the dialog's own save, as its primary button does.
    fn vim_dialog_command(
        &mut self,
        _input: EntityId,
        command_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if command_id == Command::SaveQuery.action_id() {
            self.save(window, cx);
        }
    }
}

impl EventEmitter<DocumentPreviewSaveEvent> for DocumentPreviewModal {}
impl EventEmitter<DocumentPreviewClosedEvent> for DocumentPreviewModal {}

/// Vim's listeners on the editor's container. In Insert mode the modal's
/// Escape (`Cancel`) leaves Insert mode instead of closing, and in Normal
/// mode Enter (`Execute`) moves down instead of reaching the modal.
fn vim_wrapper(element: Div, input: EntityId, cx: &mut Context<DocumentPreviewModal>) -> Div {
    let element = VimBinding::wire(element, input, cx);
    let element = VimBinding::capture_action::<crate::actions::Cancel, _>(element, input, cx);
    VimBinding::capture_action::<crate::actions::Execute, _>(element, input, cx)
}

impl Render for DocumentPreviewModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }

        let entity = cx.entity().downgrade();

        let close = move |_window: &mut Window, cx: &mut App| {
            entity.update(cx, |this, cx| this.close(cx)).ok();
        };

        // The card is sized against the data panel the dialog is drawn in, not
        // the window: the panel is shorter and narrower by the app chrome. A
        // fraction leaves a margin on a small panel and the cap keeps the
        // preferred size on a large one, so the footer never leaves the panel.
        let editor = JsonEditorView::new(
            "doc-preview",
            &self.input,
            cx.listener(|this, _, window, cx| this.save(window, cx)),
            cx.listener(|this, _, _, cx| this.close(cx)),
        )
        .validation_error(self.validation_error.clone())
        .readonly(self.vim.locked(false))
        .below_editor(self.vim.render_indicator(cx))
        .min_editor_height(MIN_EDITOR_HEIGHT)
        .show_format_buttons(
            cx.listener(|this, _, window, cx| this.format(window, cx)),
            cx.listener(|this, _, window, cx| this.compact_json(window, cx)),
        );

        Modal::new(self.title())
            .id("document-preview-modal")
            .focus_handle(&self.focus_handle)
            .on_close(close)
            .key_context(ContextId::DocumentPreviewModal.as_gpui_context())
            .icon(AppIcon::Braces)
            .width_fraction_max(DIALOG_AREA_FRACTION, DIALOG_WIDTH)
            .height_fraction_max(DIALOG_AREA_FRACTION, DIALOG_HEIGHT)
            .top_offset_shrink(DIALOG_TOP_OFFSET)
            .bottom_inset(ResultMetrics::FOOTER_HEIGHT.to_pixels(window.rem_size()))
            .block_scroll()
            .child(
                vim_wrapper(
                    self.vim
                        .leader_scope(div(), cx)
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .on_action(cx.listener(|this, _: &SaveEdit, window, cx| {
                            this.save(window, cx);
                        })),
                    self.vim.input_id(),
                    cx,
                )
                .child(editor.render(cx)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn document_preview_keys_resolve() {
        let keys = [
            "modals.document_preview.title",
            "modals.document_preview.add_title",
        ];

        for key in keys {
            let en = datatab_i18n::t!(key, locale = "en");
            assert!(!en.is_empty() && en != key, "en missing for {key}");
        }
    }
}

#[cfg(test)]
mod layout_tests {
    // Explicit imports rather than the parent glob: combining `use super::*`
    // with `#[gpui::test]` sends the gpui_macros expansion into unbounded
    // recursion.
    use super::{DOC_INDEX_NEW, DocumentPreviewModal, DocumentPreviewSaveEvent};
    use crate::accessibility::FrameCapture;
    use crate::theme;
    use gpui::{
        AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, Modifiers,
        ParentElement as _, Pixels, Render, Size, Styled as _, TestAppContext, VisualTestContext,
        Window, div, px, size,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Where the data panel of a document tab sits inside the window: below
    /// the title/search row and the tab bar, right of the sidebar, and above
    /// the command panel and the status bar.
    const PANEL_LEFT: Pixels = px(370.0);
    const PANEL_TOP: Pixels = px(83.0);
    const PANEL_BOTTOM_CHROME: Pixels = px(71.0);

    const BUTTONS: [&str; 4] = [
        "doc-preview-format",
        "doc-preview-compact",
        "doc-preview-cancel",
        "doc-preview-save",
    ];

    /// The panel the app leaves at `window`.
    fn panel_for(window: Size<Pixels>) -> Size<Pixels> {
        size(
            (window.width - PANEL_LEFT).max(px(1.0)),
            (window.height - PANEL_TOP - PANEL_BOTTOM_CHROME).max(px(1.0)),
        )
    }

    /// The divider a vertical resizable group draws between its panels
    /// (`vendor/gpui-component/src/resizable.rs:116`).
    const TASKS_PANEL_HANDLE: Pixels = px(1.0);

    /// The panel above the command panel when it is expanded at its default
    /// height (`ShellMetrics::TASKS_PANEL_HEIGHT`, `crates/bolt/src/tokens.rs`
    /// around line 1796).
    fn expanded_panel_for(window: Size<Pixels>) -> Size<Pixels> {
        let collapsed = panel_for(window);
        size(
            collapsed.width,
            (collapsed.height
                - crate::tokens::ShellMetrics::TASKS_PANEL_HEIGHT
                - TASKS_PANEL_HANDLE)
                .max(px(1.0)),
        )
    }

    /// The data panel's own footer under the dialog area, from the same token
    /// the panel uses (`ResultMetrics::FOOTER_HEIGHT`, 36 px).
    fn panel_footer() -> Pixels {
        crate::tokens::ResultMetrics::FOOTER_HEIGHT.to_pixels(px(crate::tokens::BASE_REM))
    }

    struct Host {
        modal: Entity<DocumentPreviewModal>,
        panel: Size<Pixels>,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let footer = panel_footer();

            // The app's containing block is the document row, which includes
            // the data panel's own footer; the visible dialog area stops
            // above that footer. Keep the row positioned and clip at the
            // panel, so the card must fit the visible area, not the row.
            div().size_full().pt(PANEL_TOP).pl(PANEL_LEFT).child(
                div()
                    .debug_selector(|| "test-document-panel".to_string())
                    .w(self.panel.width)
                    .h(self.panel.height)
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .w(self.panel.width)
                            .h(self.panel.height + footer)
                            .child(self.modal.clone()),
                    ),
            )
        }
    }

    struct Opened {
        window: VisualTestContext,
        modal: Entity<DocumentPreviewModal>,
        saved: Rc<RefCell<Vec<String>>>,
    }

    fn open(
        cx: &mut TestAppContext,
        window_size: Size<Pixels>,
        panel: Size<Pixels>,
        doc_index: usize,
        document_json: &str,
        vim: bool,
    ) -> Opened {
        cx.update(theme::init);
        if vim {
            cx.update(|cx| crate::vim::set_vim_enabled(cx, true));
        }

        let holder: Rc<RefCell<Option<Entity<DocumentPreviewModal>>>> = Rc::default();
        let saved: Rc<RefCell<Vec<String>>> = Rc::default();
        let built = holder.clone();
        let record = saved.clone();
        let document_json = document_json.to_string();
        let handle = cx.open_window(window_size, move |window, cx| {
            let modal = cx.new(|cx| DocumentPreviewModal::new(window, cx));
            modal.update(cx, |modal, cx| {
                modal.open(doc_index, document_json, window, cx);
            });
            cx.subscribe(
                &modal,
                move |_host, _, event: &DocumentPreviewSaveEvent, _| {
                    record.borrow_mut().push(event.document_json.clone());
                },
            )
            .detach();
            built.replace(Some(modal.clone()));
            Host { modal, panel }
        });

        let modal = holder
            .borrow()
            .clone()
            .expect("the window builds the document preview");
        let window = VisualTestContext::from_window(handle.into(), cx);
        window.run_until_parked();

        Opened {
            window,
            modal,
            saved,
        }
    }

    impl Opened {
        fn bounds(&mut self, selector: &'static str) -> Bounds<Pixels> {
            self.window
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} should be laid out"))
        }

        fn reopen(&mut self, doc_index: usize, document_json: &str) {
            let modal = self.modal.clone();
            let document_json = document_json.to_string();
            self.window.update(|window, cx| {
                modal.update(cx, |modal, cx| {
                    modal.open(doc_index, document_json, window, cx);
                });
            });
            self.window.run_until_parked();
        }

        /// Every footer button is drawn and clickable inside the data panel,
        /// which is the box the app clips the dialog to.
        fn assert_buttons_inside(&mut self, case: &str) {
            let panel = self.bounds("test-document-panel");

            for selector in BUTTONS {
                let bounds = self.bounds(selector);

                assert!(
                    bounds.size.height > px(0.0),
                    "{case}: {selector} must be visible, got {bounds:?}"
                );
                assert!(
                    bounds.top() >= panel.top() && bounds.bottom() <= panel.bottom(),
                    "{case}: {selector} must be inside the panel height {:?} at {:?}, got {bounds:?}",
                    panel.size.height,
                    panel.top()
                );
                assert!(
                    bounds.left() >= panel.left() && bounds.right() <= panel.right(),
                    "{case}: {selector} must be inside the panel width {:?} at {:?}, got {bounds:?}",
                    panel.size.width,
                    panel.left()
                );
            }
        }
    }

    fn frame_text(window: &mut VisualTestContext, capture: &FrameCapture) -> String {
        let frame = capture.frame(window);

        frame
            .nodes()
            .map(|(_, node)| node.content_text())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// A dialog opened to add a document says so, and its title follows the
    /// document it is opened on afterwards.
    #[gpui::test]
    fn the_title_names_adding_a_document_and_resets_between_opens(cx: &mut TestAppContext) {
        let window = size(px(1392.0), px(852.0));
        let mut opened = open(cx, window, panel_for(window), DOC_INDEX_NEW, "{}", false);
        let capture = FrameCapture::observe(&mut opened.window);

        let adding = frame_text(&mut opened.window, &capture);
        assert!(
            adding.contains("Add document"),
            "a new document is titled for adding: {adding:?}"
        );
        assert!(
            !adding.contains("Document Preview"),
            "a new document does not keep the preview title: {adding:?}"
        );

        opened.reopen(0, "{}");
        let existing = frame_text(&mut opened.window, &capture);
        assert!(
            existing.contains("Document Preview"),
            "an existing document keeps the preview title: {existing:?}"
        );
        assert!(
            !existing.contains("Add document"),
            "an existing document does not keep the add title: {existing:?}"
        );

        opened.reopen(DOC_INDEX_NEW, "{}");
        let adding_again = frame_text(&mut opened.window, &capture);
        assert!(
            adding_again.contains("Add document"),
            "adding after an edit is titled for adding again: {adding_again:?}"
        );
    }

    /// Every footer button stays inside the data panel at the size the bug was
    /// seen, at the smallest main window, with the command panel expanded, and
    /// at 1440x900.
    #[gpui::test]
    fn the_footer_stays_inside_the_panel_at_every_main_window_size(cx: &mut TestAppContext) {
        let reported = size(px(1392.0), px(852.0));
        let smallest = size(px(800.0), px(600.0));
        let large = size(px(1440.0), px(900.0));

        for (window, panel) in [
            (reported, panel_for(reported)),
            (smallest, panel_for(smallest)),
            (smallest, expanded_panel_for(smallest)),
            (large, panel_for(large)),
        ] {
            let mut opened = open(cx, window, panel, 0, "{}", false);

            opened.assert_buttons_inside(&format!(
                "{}x{} window, {}x{} panel",
                window.width, window.height, panel.width, panel.height
            ));
        }
    }

    /// A long document, and the error line an invalid save adds, leave the
    /// footer inside a small panel.
    #[gpui::test]
    fn the_footer_stays_inside_a_small_panel_with_a_long_document_and_an_error(
        cx: &mut TestAppContext,
    ) {
        let window = size(px(800.0), px(600.0));
        let long = serde_json::to_string_pretty(&serde_json::Value::Object(
            (0..400)
                .map(|index| {
                    (
                        format!("field_{index}"),
                        serde_json::Value::String(format!("value {index}")),
                    )
                })
                .collect(),
        ))
        .expect("the long document is valid JSON");
        let mut opened = open(cx, window, panel_for(window), 0, &long, false);

        opened.assert_buttons_inside("800x600 with a long document");

        let modal = opened.modal.clone();
        opened.window.update(|window, cx| {
            modal.update(cx, |modal, cx| {
                modal.input.update(cx, |input, cx| {
                    input.set_value("{", window, cx);
                });
            });
        });
        opened.window.run_until_parked();

        let save = opened.bounds("doc-preview-save");
        opened
            .window
            .simulate_click(save.center(), Modifiers::default());
        opened.window.run_until_parked();

        assert!(
            opened
                .window
                .update(|_, cx| opened.modal.read(cx).validation_error.is_some()),
            "the invalid save shows its error line"
        );
        assert!(
            opened
                .window
                .update(|_, cx| opened.modal.read(cx).is_visible()),
            "an invalid save keeps the dialog open"
        );
        opened.assert_buttons_inside("800x600 with a long document and an error line");
    }

    /// The tallest chrome the minimum window can show: the 800x600 panel with
    /// the command panel expanded at its default 190 px (`ShellMetrics::
    /// TASKS_PANEL_HEIGHT`) above its 1 px resize handle.
    #[gpui::test]
    fn the_footer_survives_the_expanded_command_panel_with_vim_and_an_error(
        cx: &mut TestAppContext,
    ) {
        let window = size(px(800.0), px(600.0));
        let panel = expanded_panel_for(window);
        let long = serde_json::to_string_pretty(&serde_json::Value::Object(
            (0..400)
                .map(|index| {
                    (
                        format!("field_{index}"),
                        serde_json::Value::String(format!("value {index}")),
                    )
                })
                .collect(),
        ))
        .expect("the long document is valid JSON");
        let mut opened = open(cx, window, panel, 0, &long, true);

        let modal = opened.modal.clone();
        opened.window.update(|window, cx| {
            modal.update(cx, |modal, cx| {
                modal.input.update(cx, |input, cx| {
                    input.set_value("{", window, cx);
                });
            });
        });
        opened.window.run_until_parked();
        let save = opened.bounds("doc-preview-save");
        opened
            .window
            .simulate_click(save.center(), Modifiers::default());
        opened.window.run_until_parked();

        assert!(
            opened
                .window
                .update(|_, cx| opened.modal.read(cx).validation_error.is_some()),
            "the invalid save shows its error line"
        );
        opened.assert_buttons_inside(
            "800x600 with the command panel expanded, Vim mode, a long document and an error line",
        );
    }

    /// Vim mode adds its indicator line under the editor; the footer still
    /// stays inside a small panel.
    #[gpui::test]
    fn the_footer_stays_inside_a_small_panel_in_vim_mode(cx: &mut TestAppContext) {
        let window = size(px(800.0), px(600.0));
        let mut opened = open(cx, window, panel_for(window), 0, "{}", true);

        assert!(
            opened
                .window
                .update(|_, cx| opened.modal.read(cx).vim.mode().is_some()),
            "Vim mode is on, and its indicator takes a line under the editor"
        );
        opened.assert_buttons_inside("800x600 in Vim mode");
    }

    /// The Save button of a small panel is clickable where it is drawn.
    #[gpui::test]
    fn save_is_clickable_in_a_small_panel(cx: &mut TestAppContext) {
        let window = size(px(800.0), px(600.0));
        let mut opened = open(cx, window, panel_for(window), DOC_INDEX_NEW, "{}", false);
        let save = opened.bounds("doc-preview-save");

        opened
            .window
            .simulate_click(save.center(), Modifiers::default());
        opened.window.run_until_parked();

        assert_eq!(
            opened.saved.borrow().clone(),
            vec!["{}".to_string()],
            "the Save button saves the document"
        );
        assert!(
            !opened
                .window
                .update(|_, cx| opened.modal.read(cx).is_visible()),
            "the Save button closes the dialog"
        );
    }
}

#[cfg(test)]
mod keyboard_tests {
    // Explicit imports rather than the parent glob: combining `use super::*`
    // with `#[gpui::test]` sends the gpui_macros expansion into unbounded
    // recursion.
    use super::{DocumentPreviewModal, DocumentPreviewSaveEvent};
    use crate::actions::RunCommand;
    use gpui::{
        AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
        Render, SharedString, Styled as _, TestAppContext, Window, div,
    };

    /// Stands in for the document behind the dialog: records every keymap
    /// command that bubbles out of it and every saved document.
    struct Host {
        modal: Entity<DocumentPreviewModal>,
        commands: Vec<SharedString>,
        saved: Vec<String>,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .on_action(cx.listener(|this, action: &RunCommand, _, _| {
                    this.commands.push(action.command.clone());
                }))
                .child(self.modal.clone())
        }
    }

    fn host(window: &mut Window, cx: &mut Context<Host>) -> Host {
        let modal = cx.new(|cx| DocumentPreviewModal::new(window, cx));
        cx.subscribe(&modal, |host, _, event: &DocumentPreviewSaveEvent, _| {
            host.saved.push(event.document_json.clone());
        })
        .detach();

        Host {
            modal,
            commands: Vec::new(),
            saved: Vec::new(),
        }
    }

    /// Opening the preview puts the keyboard in its text buffer: text typed
    /// through the window reaches the editor without a click first, and
    /// Escape still closes the dialog from there.
    #[gpui::test]
    fn typing_right_after_opening_reaches_the_editor(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::modals::modal::install_modal_seams(cx);
            cx.bind_keys([gpui::KeyBinding::new(
                "escape",
                crate::actions::Cancel,
                Some(datatab_core::keymap_types::ContextId::DocumentPreviewModal.as_gpui_context()),
            )]);
        });

        let (host, window) = cx.add_window_view(host);
        let modal = window.update(|_, cx| host.read(cx).modal.clone());

        window.update(|window, cx| {
            modal.update(cx, |modal, cx| {
                modal.open(0, String::new(), window, cx);
            });
        });
        window.update(|window, _| window.refresh());
        window.run_until_parked();

        window.simulate_input("typed");
        window.run_until_parked();

        let value = window.update(|_, cx| modal.read(cx).input.read(cx).value().to_string());
        assert_eq!(value, "typed", "typing reaches the editor without a click");

        window.simulate_keystrokes("escape");

        assert!(
            !window.update(|_, cx| modal.read(cx).is_visible()),
            "Escape closes the preview while its buffer has focus"
        );
    }

    /// With Vim mode on, the first Escape leaves Insert mode and keeps the
    /// document open; the second closes it.
    #[gpui::test]
    fn vim_mode_escape_leaves_insert_before_closing(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::modals::modal::install_modal_seams(cx);
            crate::actions::record_last_keystroke(cx);
            crate::vim::set_vim_enabled(cx, true);
            let context =
                datatab_core::keymap_types::ContextId::DocumentPreviewModal.as_gpui_context();
            cx.bind_keys([gpui::KeyBinding::new(
                "escape",
                crate::actions::Cancel,
                Some(context),
            )]);
        });

        let (host, window) = cx.add_window_view(host);
        let modal = window.update(|_, cx| host.read(cx).modal.clone());

        window.update(|window, cx| {
            modal.update(cx, |modal, cx| {
                modal.open(0, "{}".to_string(), window, cx);
            });
        });
        window.run_until_parked();

        window.simulate_keystrokes("a");
        window.simulate_input("1");
        window.simulate_keystrokes("escape");
        window.run_until_parked();
        assert_eq!(
            window.update(|_, cx| modal.read(cx).input.read(cx).value().to_string()),
            "{1}"
        );
        assert!(window.update(|_, cx| modal.read(cx).is_visible()));

        window.simulate_keystrokes("escape");
        window.run_until_parked();
        assert!(!window.update(|_, cx| modal.read(cx).is_visible()));
    }

    /// `<leader> s` saves the document through the dialog's own save and
    /// closes it; nothing reaches the document behind the dialog.
    #[gpui::test]
    fn leader_s_saves_the_document(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::modals::modal::install_modal_seams(cx);
            crate::actions::record_last_keystroke(cx);
            crate::vim::set_vim_enabled(cx, true);
            let leader = datatab_core::keymap_types::ContextId::VimNormal.default_predicate();
            cx.bind_keys([gpui::KeyBinding::new(
                "space s",
                crate::vim::LeaderCommand::new("save_query"),
                Some(leader),
            )]);
        });

        let (host, window) = cx.add_window_view(host);
        let modal = window.update(|_, cx| host.read(cx).modal.clone());

        window.update(|window, cx| {
            modal.update(cx, |modal, cx| {
                modal.open(0, "{}".to_string(), window, cx);
                modal.input.update(cx, |state, cx| state.focus(window, cx));
            });
        });
        window.run_until_parked();

        window.simulate_keystrokes("space s");
        window.run_until_parked();

        assert_eq!(
            window.update(|_, cx| host.read(cx).saved.clone()),
            vec!["{}".to_string()]
        );
        assert!(!window.update(|_, cx| modal.read(cx).is_visible()));
        assert!(
            window.update(|_, cx| host.read(cx).commands.is_empty()),
            "Save never reaches the document behind the dialog"
        );
    }
}
