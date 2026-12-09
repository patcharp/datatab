use crate::controls::{Button, Checkbox};
use crate::icons::AppIcon;
use crate::modals::modal::{Modal, ModalFocus, ModalVariant};
use crate::modals::parts::{modal_frame, modal_lead};
use crate::primitives::Icon;
use crate::tokens::{ChromeColors, ModalMetrics};
use datatab_core::LogErr;
use datatab_core::document_id::DocumentId;
use gpui::prelude::*;
use gpui::{Context, EventEmitter, Window, div};
use gpui_component::ActiveTheme;
use std::collections::HashMap;

/// Event emitted when the user resolves the modal.
#[derive(Clone, Debug)]
pub enum UnsavedChangesOutcome {
    /// User chose "Don't save" — caller should discard changes and close the
    /// listed documents. Carries exactly the documents the modal was opened
    /// for, so a caller asked about one tab cannot close the others.
    DiscardAll(Vec<DocumentId>),
    /// User chose "Cancel" — abort the close/quit flow.
    Cancelled,
    /// User chose "Save selected" — caller should save the given document IDs.
    SaveSelected(Vec<DocumentId>),
}

/// What closing a document does with its pending edits.
///
/// The dialog names the action per entry: saving a document's own file and
/// applying a table's staged edits are not the same thing to the reader, even
/// when both mean "keep my work".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    /// Write the document's own file.
    Save,
    /// Run the grid's staged edits against the database.
    Apply,
}

/// One dirty document entry passed when opening the modal.
#[derive(Clone, Debug)]
pub struct DirtySummaryEntry {
    pub id: DocumentId,
    pub name: String,
    pub summary: String,
    /// What this entry's pending edits are brought to when the dialog's confirm
    /// action runs.
    pub action: CloseAction,
    /// The document has already sent a write that has not landed. It lands
    /// whatever the tab does, so the dialog offers no discard for it.
    pub write_in_flight: bool,
}

/// Request payload for `pending_modal_open` on the workspace.
#[derive(Clone, Debug)]
pub struct UnsavedChangesRequest {
    pub entries: Vec<DirtySummaryEntry>,
}

/// Modal entity for the "unsaved changes" confirmation.
///
/// Uses `Modal` (`ModalVariant::Default`) (480 px).
pub struct ModalUnsavedChanges {
    entries: Vec<DirtySummaryEntry>,
    selected: HashMap<DocumentId, bool>,
    visible: bool,
    focus: ModalFocus,
}

impl ModalUnsavedChanges {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            entries: Vec::new(),
            selected: HashMap::new(),
            visible: false,
            focus: ModalFocus::new(cx),
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn open(&mut self, request: UnsavedChangesRequest, cx: &mut Context<Self>) {
        self.selected = request.entries.iter().map(|e| (e.id, true)).collect();
        self.entries = request.entries;
        self.visible = true;
        self.focus.focus_on_next_render();
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.entries.clear();
        self.selected.clear();
        self.focus.restore(cx);
        cx.notify();
    }

    /// Number of currently-selected entries.
    pub fn selected_count(&self) -> usize {
        self.selected.values().filter(|&&v| v).count()
    }

    /// Resolve the modal as if "Save selected" was clicked: emit the checked
    /// ids and close. The keyboard path (ConfirmModal keymap) uses this so
    /// Enter resolves the modal through the same outcome handler as a mouse
    /// click.
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        // The Save button is disabled at zero selections; Enter must not close
        // the dialog over an operation the user cannot trigger either.
        if self.selected_count() == 0 {
            return;
        }

        let ids = self.selected_ids();
        cx.emit(UnsavedChangesOutcome::SaveSelected(ids));
        self.close(cx);
    }

    /// Resolve the modal as if the cancel button was clicked.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(UnsavedChangesOutcome::Cancelled);
        self.close(cx);
    }

    fn toggle(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let entry = self.selected.entry(id).or_insert(false);
        *entry = !*entry;
        cx.notify();
    }

    fn set_selected(&mut self, id: DocumentId, checked: bool, cx: &mut Context<Self>) {
        self.selected.insert(id, checked);
        cx.notify();
    }

    fn selected_ids(&self) -> Vec<DocumentId> {
        self.selected
            .iter()
            .filter_map(|(id, &checked)| if checked { Some(*id) } else { None })
            .collect()
    }

    /// The ids of the documents whose write is already sent.
    fn sent_write_ids(&self) -> Vec<DocumentId> {
        self.entries
            .iter()
            .filter(|entry| entry.write_in_flight)
            .map(|entry| entry.id)
            .collect()
    }

    /// The action of every selected entry, in no particular order.
    fn selected_actions(&self) -> Vec<CloseAction> {
        self.entries
            .iter()
            .filter(|entry| self.selected.get(&entry.id).copied().unwrap_or(false))
            .map(|entry| entry.action)
            .collect()
    }
}

/// What an entry's pending edits are, with the verb that names the action.
fn action_summary(action: CloseAction, summary: &str) -> String {
    let verb = match action {
        CloseAction::Save => datatab_i18n::t!("modals.unsaved_changes.action.save"),
        CloseAction::Apply => datatab_i18n::t!("modals.unsaved_changes.action.apply"),
    };

    format!("{verb} · {summary}")
}

/// Label for the confirm button, with the selected count interpolated.
///
/// The verb follows what the selected entries do: a selection of grids is
/// applied, not saved. Any other selection keeps the save wording the footer has
/// always used, including a mixed one, because each entry's own line is what
/// names the action it takes.
///
/// Uses the singular catalog bucket only for exactly one selected document;
/// every other count, including zero, uses the plural bucket.
fn confirm_label(actions: &[CloseAction]) -> String {
    let count = actions.len();
    let applies = !actions.is_empty() && actions.iter().all(|action| *action == CloseAction::Apply);

    match (applies, count == 1) {
        (true, true) => {
            datatab_i18n::t!("modals.unsaved_changes.apply_selected.one", count = count)
        }
        (true, false) => {
            datatab_i18n::t!("modals.unsaved_changes.apply_selected.many", count = count)
        }
        (false, true) => {
            datatab_i18n::t!("modals.unsaved_changes.save_selected.one", count = count)
        }
        (false, false) => {
            datatab_i18n::t!("modals.unsaved_changes.save_selected.many", count = count)
        }
    }
}

impl EventEmitter<UnsavedChangesOutcome> for ModalUnsavedChanges {}

impl Render for ModalUnsavedChanges {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }

        self.focus.apply_pending(window, cx);

        let theme = cx.theme();
        let selected_count = self.selected_count();
        let divider = theme.table_row_border;
        let last_row = self.entries.len().saturating_sub(1);

        let mut rows = modal_frame(cx);

        for (row_idx, entry) in self.entries.iter().enumerate() {
            let id = entry.id;
            let is_checked = self.selected.get(&id).copied().unwrap_or(false);
            let summary = action_summary(entry.action, &entry.summary);
            let icon = match entry.action {
                CloseAction::Save => AppIcon::FileCode,
                CloseAction::Apply => AppIcon::Table,
            };

            rows = rows.child(
                div()
                    .id(("unsaved-row", row_idx))
                    .flex()
                    .items_center()
                    .gap(ModalMetrics::LIST_ROW_GAP)
                    .h(ModalMetrics::LIST_ROW_HEIGHT)
                    .px(ModalMetrics::LIST_ROW_PADDING_X)
                    .when(row_idx < last_row, |row| {
                        row.border_b_1().border_color(divider)
                    })
                    .cursor_pointer()
                    .hover(|row| row.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.toggle(id, cx);
                    }))
                    // A click on the checkbox itself does not reach the row, so
                    // each click toggles the entry exactly once.
                    .child(
                        Checkbox::new(("unsaved-check", row_idx))
                            .checked(is_checked)
                            .aria_label(entry.name.clone())
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                this.set_selected(id, *checked, cx);
                            })),
                    )
                    .child(
                        Icon::new(icon)
                            .size(ModalMetrics::LIST_ICON)
                            .color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(ChromeColors::strong(theme))
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(ModalMetrics::LIST_DETAIL_FONT)
                            .text_color(theme.muted_foreground)
                            .child(summary),
                    ),
            );
        }

        let body = div()
            .flex()
            .flex_col()
            .gap(ModalMetrics::BODY_GAP)
            .child(modal_lead(
                datatab_i18n::t!("modals.unsaved_changes.prompt"),
                cx,
            ))
            .child(rows);

        let on_discard = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            let ids = this.entries.iter().map(|entry| entry.id).collect();
            cx.emit(UnsavedChangesOutcome::DiscardAll(ids));
            this.close(cx);
        });

        let on_wait = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            // A sent write lands whatever the tab does, so waiting is the only
            // way to close over it: the document's own close path arm asks to
            // close once the write does, and stays open if it fails.
            let ids = this.sent_write_ids();
            cx.emit(UnsavedChangesOutcome::SaveSelected(ids));
            this.close(cx);
        });

        let on_cancel = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            this.cancel(cx);
        });

        let save_label = confirm_label(&self.selected_actions());
        let save_enabled = selected_count > 0;

        let on_save = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            this.confirm(cx);
        });

        let mut footer = div().flex().items_center().gap(ModalMetrics::FOOTER_GAP);

        // A write already sent cannot be taken back, so the dialog offers no
        // discard while one is listed: it offers to wait for it instead.
        let sent = self.sent_write_ids();

        footer = if sent.is_empty() {
            footer.child(
                Button::new(
                    "unsaved-discard",
                    datatab_i18n::t!("modals.unsaved_changes.dont_save"),
                )
                .on_click(on_discard),
            )
        } else {
            footer.child(
                Button::new(
                    "unsaved-wait",
                    datatab_i18n::t!("modals.unsaved_changes.wait_then_close"),
                )
                .on_click(on_wait),
            )
        };

        let footer = footer
            .child(
                Button::new(
                    "unsaved-cancel",
                    datatab_i18n::t!("modals.unsaved_changes.cancel"),
                )
                .on_click(on_cancel),
            )
            .child(
                Button::new("unsaved-save", save_label)
                    .primary()
                    .icon(AppIcon::Save)
                    .disabled(!save_enabled)
                    .on_click(on_save),
            );

        Modal::new(datatab_i18n::t!("modals.unsaved_changes.title"))
            .body(body)
            .footer(footer)
            .icon(AppIcon::Save)
            .variant(ModalVariant::Default)
            .width(ModalMetrics::WIDTH)
            .focus_handle(self.focus.handle())
            .on_close({
                let entity = cx.entity().downgrade();
                move |_, cx| {
                    entity.update(cx, |this, cx| this.cancel(cx)).log_err();
                }
            })
            .on_confirm({
                let entity = cx.entity().downgrade();
                move |_, cx| {
                    entity.update(cx, |this, cx| this.confirm(cx)).log_err();
                }
            })
            .confirm_enabled(save_enabled)
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// Unit tests — pure logic, no GPUI context required
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn make_id() -> DocumentId {
        DocumentId(Uuid::new_v4())
    }

    fn make_entry(id: DocumentId, name: &str) -> DirtySummaryEntry {
        DirtySummaryEntry {
            id,
            name: name.to_string(),
            summary: "+3/-1 lines".to_string(),
            action: CloseAction::Save,
            write_in_flight: false,
        }
    }

    fn modal_with(entries: Vec<DirtySummaryEntry>) -> ModalUnsavedChanges {
        let selected: HashMap<DocumentId, bool> = entries.iter().map(|e| (e.id, true)).collect();
        let focus = gpui::TestAppContext::single().update(ModalFocus::new);
        ModalUnsavedChanges {
            entries,
            selected,
            visible: true,
            focus,
        }
    }

    #[test]
    fn selected_count_all_checked() {
        let a = make_id();
        let b = make_id();
        let modal = modal_with(vec![make_entry(a, "query.sql"), make_entry(b, "notes.sql")]);
        assert_eq!(modal.selected_count(), 2);
    }

    #[test]
    fn selected_count_none_checked() {
        let a = make_id();
        let mut modal = modal_with(vec![make_entry(a, "query.sql")]);
        modal.selected.insert(a, false);
        assert_eq!(modal.selected_count(), 0);
    }

    #[test]
    fn save_selected_disabled_when_zero_checked() {
        let a = make_id();
        let mut modal = modal_with(vec![make_entry(a, "query.sql")]);
        modal.selected.insert(a, false);
        assert_eq!(
            modal.selected_count(),
            0,
            "count zero means button is disabled"
        );
    }

    #[test]
    fn selected_ids_returns_only_checked() {
        let a = make_id();
        let b = make_id();
        let mut modal = modal_with(vec![make_entry(a, "a.sql"), make_entry(b, "b.sql")]);
        modal.selected.insert(b, false);
        let ids = modal.selected_ids();
        assert_eq!(ids, vec![a]);
    }

    #[test]
    fn toggle_flips_state() {
        // Toggle without a GPUI context — we test the HashMap directly.
        let a = make_id();
        let mut modal = modal_with(vec![make_entry(a, "a.sql")]);
        assert!(modal.selected[&a]);
        *modal.selected.entry(a).or_insert(false) ^= true;
        assert!(!modal.selected[&a]);
        *modal.selected.entry(a).or_insert(false) ^= true;
        assert!(modal.selected[&a]);
    }

    #[test]
    fn unsaved_changes_keys_resolve() {
        let keys = [
            "modals.unsaved_changes.title",
            "modals.unsaved_changes.prompt",
            "modals.unsaved_changes.save_selected.one",
            "modals.unsaved_changes.save_selected.many",
            "modals.unsaved_changes.cannot_save.one",
            "modals.unsaved_changes.cannot_save.many",
            "modals.unsaved_changes.dont_save",
            "modals.unsaved_changes.wait_then_close",
            "modals.unsaved_changes.cancel",
        ];

        for key in keys {
            let en = datatab_i18n::t!(key, locale = "en");
            assert!(!en.is_empty() && en != key, "en missing for {key}");
        }
    }

    #[test]
    fn confirm_label_uses_singular_bucket_for_one() {
        let label = confirm_label(&[CloseAction::Save]);
        assert!(label.contains('1'));
        assert_eq!(
            label,
            datatab_i18n::t!("modals.unsaved_changes.save_selected.one", count = 1)
        );
    }

    #[test]
    fn confirm_label_uses_the_plural_bucket_for_zero_and_many() {
        let zero = confirm_label(&[]);
        assert!(zero.contains('0'));

        let many = confirm_label(&[CloseAction::Save, CloseAction::Save]);
        assert!(many.contains('2'));
        assert_eq!(
            many,
            datatab_i18n::t!("modals.unsaved_changes.save_selected.many", count = 2)
        );
    }

    /// A selection of grids is applied, and the footer is where that verb shows.
    #[test]
    fn confirm_label_uses_the_apply_verb_for_a_selection_of_grids() {
        let label = confirm_label(&[CloseAction::Apply, CloseAction::Apply]);

        assert_eq!(
            label,
            datatab_i18n::t!("modals.unsaved_changes.apply_selected.many", count = 2),
            "two grids are applied, not saved"
        );
        assert_eq!(
            confirm_label(&[CloseAction::Apply]),
            datatab_i18n::t!("modals.unsaved_changes.apply_selected.one", count = 1)
        );
    }

    /// A file-backed document keeps the save wording, and a mixed selection keeps
    /// it too: each entry's own line is what names its action.
    #[test]
    fn confirm_label_keeps_the_save_verb_for_every_other_selection() {
        let saved = confirm_label(&[CloseAction::Save]);
        let mixed = confirm_label(&[CloseAction::Save, CloseAction::Apply]);

        assert_eq!(
            saved,
            datatab_i18n::t!("modals.unsaved_changes.save_selected.one", count = 1)
        );
        assert_eq!(
            mixed,
            datatab_i18n::t!("modals.unsaved_changes.save_selected.many", count = 2)
        );
    }

    /// The entry's own line carries the verb, so a reader can tell a grid from a
    /// file without opening either.
    #[test]
    fn an_entry_line_names_the_action_before_what_is_pending() {
        let applied = action_summary(CloseAction::Apply, "3 edits · 1 delete");
        let saved = action_summary(CloseAction::Save, "1 statement");

        assert!(
            applied.starts_with(&datatab_i18n::t!("modals.unsaved_changes.action.apply")),
            "a grid's line starts with its own verb: {applied}"
        );
        assert!(applied.ends_with("3 edits · 1 delete"), "{applied}");
        assert!(
            saved.starts_with(&datatab_i18n::t!("modals.unsaved_changes.action.save")),
            "a file's line starts with its own verb: {saved}"
        );
        assert_ne!(applied, saved);
    }
}

#[cfg(test)]
mod confirm_keyboard_tests {
    // Explicit imports rather than the parent glob: combining `use super::*`
    // with `#[gpui::test]` sends the gpui_macros expansion into unbounded
    // recursion.
    use super::{
        CloseAction, DirtySummaryEntry, ModalUnsavedChanges, UnsavedChangesOutcome,
        UnsavedChangesRequest,
    };
    use datatab_core::document_id::DocumentId;
    use gpui::{AppContext, TestAppContext};
    use std::cell::RefCell;
    use std::rc::Rc;
    use uuid::Uuid;

    /// Enter must behave like the Save button: with nothing checked the button
    /// is disabled, so the dialog stays open instead of resolving to a save of
    /// nothing.
    #[gpui::test]
    fn enter_with_nothing_checked_keeps_the_dialog_open(cx: &mut TestAppContext) {
        let id = DocumentId(Uuid::new_v4());
        let modal = cx.new(ModalUnsavedChanges::new);

        cx.update(|cx| {
            modal.update(cx, |modal, cx| {
                modal.open(
                    UnsavedChangesRequest {
                        entries: vec![DirtySummaryEntry {
                            id,
                            name: "query.sql".to_string(),
                            summary: "+1/-1 lines".to_string(),
                            action: CloseAction::Save,
                            write_in_flight: false,
                        }],
                    },
                    cx,
                );
                modal.selected.insert(id, false);
            });
        });

        let outcomes: Rc<RefCell<Vec<UnsavedChangesOutcome>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = outcomes.clone();
        cx.update(|cx| {
            cx.subscribe(&modal, move |_, event: &UnsavedChangesOutcome, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });

        cx.update(|cx| {
            modal.update(cx, |modal, cx| modal.confirm(cx));
        });

        assert!(
            outcomes.borrow().is_empty(),
            "Enter must not resolve the dialog while nothing is selected"
        );
        let visible = cx.update(|cx| modal.read(cx).is_visible());
        assert!(visible, "the dialog stays open for the user to choose");
    }

    /// Enter and Escape never discard: with a sent write listed, Enter
    /// resolves as a save and Escape as a cancel, and the dialog emits no
    /// `DiscardAll`.
    #[gpui::test]
    fn enter_and_escape_never_discard_a_sent_write(cx: &mut TestAppContext) {
        let id = DocumentId(Uuid::new_v4());
        let modal = cx.new(ModalUnsavedChanges::new);

        cx.update(|cx| {
            modal.update(cx, |modal, cx| {
                modal.open(
                    UnsavedChangesRequest {
                        entries: vec![DirtySummaryEntry {
                            id,
                            name: "orders".to_string(),
                            summary: "Apply · Saving changes…".to_string(),
                            action: CloseAction::Apply,
                            write_in_flight: true,
                        }],
                    },
                    cx,
                );
            });
        });

        let outcomes: Rc<RefCell<Vec<UnsavedChangesOutcome>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = outcomes.clone();
        cx.update(|cx| {
            cx.subscribe(&modal, move |_, event: &UnsavedChangesOutcome, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });

        cx.update(|cx| {
            modal.update(cx, |modal, cx| modal.confirm(cx));
            modal.update(cx, |modal, cx| modal.cancel(cx));
        });

        let outcomes = outcomes.borrow();
        assert!(
            !outcomes
                .iter()
                .any(|outcome| matches!(outcome, UnsavedChangesOutcome::DiscardAll(_))),
            "the keyboard must never discard a sent write: {outcomes:?}"
        );
    }
}

/// What the dialog offers for a document whose write is already sent (#746).
#[cfg(test)]
mod sent_write_tests {
    // Explicit imports rather than the parent glob: combining `use super::*`
    // with `#[gpui::test]` sends the gpui_macros expansion into unbounded
    // recursion.
    use super::{
        CloseAction, DirtySummaryEntry, ModalUnsavedChanges, UnsavedChangesOutcome,
        UnsavedChangesRequest,
    };
    use crate::theme;
    use datatab_core::document_id::DocumentId;
    use gpui::prelude::*;
    use gpui::{
        AnyView, Bounds, Context, Modifiers, Pixels, Point, TestAppContext, VisualTestContext,
        Window, div, point,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Host {
        modal: AnyView,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.modal.clone())
        }
    }

    /// Opens the dialog with `entries` and hands its window and the outcomes
    /// it emits to `check`.
    fn with_dialog(
        cx: &mut TestAppContext,
        entries: Vec<DirtySummaryEntry>,
        check: impl FnOnce(&mut VisualTestContext, &Rc<RefCell<Vec<UnsavedChangesOutcome>>>),
    ) {
        cx.update(theme::init);

        let modal = cx.update(|cx| {
            let modal = cx.new(ModalUnsavedChanges::new);
            modal.update(cx, |modal, cx| {
                modal.open(UnsavedChangesRequest { entries }, cx);
            });
            modal
        });

        let outcomes: Rc<RefCell<Vec<UnsavedChangesOutcome>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = outcomes.clone();
        cx.update(|cx| {
            cx.subscribe(&modal, move |_, event: &UnsavedChangesOutcome, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });

        let (_, window) = cx.add_window_view({
            let modal = modal.clone();
            move |_, _| Host {
                modal: modal.into(),
            }
        });
        window.run_until_parked();

        check(window, &outcomes);
    }

    fn entry(id: DocumentId, write_in_flight: bool) -> DirtySummaryEntry {
        DirtySummaryEntry {
            id,
            name: "orders".to_string(),
            summary: "Apply · Saving changes…".to_string(),
            action: CloseAction::Apply,
            write_in_flight,
        }
    }

    fn center(bounds: Bounds<Pixels>) -> Point<Pixels> {
        point(
            bounds.origin.x + bounds.size.width / 2.0,
            bounds.origin.y + bounds.size.height / 2.0,
        )
    }

    /// A write already sent lands whatever the tab does, so the dialog offers
    /// to wait for it instead of offering a discard that cannot stop it.
    #[gpui::test]
    fn a_sent_write_offers_wait_and_never_discard(cx: &mut TestAppContext) {
        let id = DocumentId::new();
        with_dialog(cx, vec![entry(id, true)], |window, outcomes| {
            let wait = window
                .debug_bounds("unsaved-wait")
                .expect("the dialog offers to wait for a sent write");
            assert!(
                window.debug_bounds("unsaved-discard").is_none(),
                "a sent write cannot be discarded, so the dialog must not offer it"
            );

            window.simulate_click(center(wait), Modifiers::none());
            window.run_until_parked();

            let outcomes = outcomes.borrow();
            assert_eq!(outcomes.len(), 1, "one answer, got {outcomes:?}");
            assert!(
                outcomes.first().is_some_and(
                    |outcome| matches!(outcome, UnsavedChangesOutcome::SaveSelected(ids) if ids == &[id])
                ),
                "waiting keeps the sent write and asks to close once it lands: {outcomes:?}"
            );
        });
    }

    /// Work that is not sent yet keeps today's dialog: "Don't save" stays.
    #[gpui::test]
    fn unsent_work_still_offers_discard(cx: &mut TestAppContext) {
        let id = DocumentId::new();
        with_dialog(cx, vec![entry(id, false)], |window, _outcomes| {
            assert!(
                window.debug_bounds("unsaved-discard").is_some(),
                "unsent work can still be discarded"
            );
            assert!(
                window.debug_bounds("unsaved-wait").is_none(),
                "nothing is in flight, so there is nothing to wait for"
            );
        });
    }
}
