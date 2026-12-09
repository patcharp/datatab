use datatab_app::keymap::Modifiers;
use datatab_components::controls::{InputEvent, InputState};
use datatab_ui_base::keymap::key_chord_from_gpui;
use gpui::{App, Context, Entity, EventEmitter, KeyDownEvent, Subscription, Window};

use super::confirmation::{ConfirmAction, Confirmation};
use super::section_trait::SectionFocusEvent;

/// Where the keyboard goes after a form load. `Keep` is for a list key that
/// loads a row while the list keeps the keyboard, and for a button that keeps
/// its own focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FormLoadFocus {
    Form,
    List,
    Keep,
}

/// One request to load an entry into a section's form, or to start the empty
/// form. `None` is the new/cleared form. The request is either applied at once
/// or held while the discard prompt asks about an unsaved form.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct FormLoad<Entry> {
    pub(crate) entry: Option<Entry>,
    pub(crate) focus: FormLoadFocus,
}

impl<Entry> FormLoad<Entry> {
    pub(crate) fn entry(entry: Entry, focus: FormLoadFocus) -> Self {
        Self {
            entry: Some(entry),
            focus,
        }
    }

    pub(crate) fn new_form(focus: FormLoadFocus) -> Self {
        Self { entry: None, focus }
    }
}

pub(crate) trait FormSection: Sized + 'static {
    type Focus: Copy + PartialEq + std::fmt::Debug;
    type FormField: Copy + PartialEq + std::fmt::Debug;
    /// The identity of the saved entry loaded in the form; `None` while the
    /// form holds a new entry.
    type Entry: Clone + PartialEq + 'static;

    fn focus_area(&self) -> Self::Focus;
    fn set_focus_area(&mut self, focus: Self::Focus);

    fn form_field(&self) -> Self::FormField;
    fn set_form_field(&mut self, field: Self::FormField);

    fn editing_field(&self) -> bool;
    fn set_editing_field(&mut self, editing: bool);

    fn switching_input(&self) -> bool;
    fn set_switching_input(&mut self, switching: bool);

    fn content_focused(&self) -> bool;

    fn list_focus() -> Self::Focus;
    fn form_focus() -> Self::Focus;
    fn first_form_field() -> Self::FormField;

    fn form_rows(&self) -> Vec<Vec<Self::FormField>>;
    fn is_input_field(field: Self::FormField) -> bool;

    /// The saved entry the form holds, or `None` for a new form.
    fn loaded_entry(&self) -> Option<Self::Entry>;

    /// Whether the form holds a draft the page would lose.
    fn has_unsaved_form_changes(&self, cx: &App) -> bool;

    /// Loads `entry` into the form, or clears it for `None`. The page sets its
    /// list selection here; the shared guard places the keyboard afterwards.
    fn load_form_entry(
        &mut self,
        entry: Option<Self::Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    fn discard_dialog_title(&self) -> &'static str {
        "settings.discard.title"
    }

    fn discard_dialog_body(&self) -> &'static str {
        "settings.discard.close_body"
    }

    fn pending_form_load(&self) -> Option<&FormLoad<Self::Entry>>;
    fn set_pending_form_load(&mut self, load: Option<FormLoad<Self::Entry>>);

    /// The one check every list move, row click, `n`, New and form re-entry
    /// goes through. Asking for the entry already loaded only takes the
    /// keyboard: the typed text stays and nothing is reloaded. Otherwise an
    /// unsaved form parks the request behind the discard prompt.
    fn request_form_load(
        &mut self,
        load: FormLoad<Self::Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = &load.entry
            && self.loaded_entry().as_ref() == Some(entry)
        {
            self.apply_form_focus(load.focus);
            cx.notify();
            return;
        }

        if self.has_unsaved_form_changes(cx) {
            self.set_pending_form_load(Some(load));
            cx.notify();
            return;
        }

        self.apply_form_load(load, window, cx);
    }

    fn apply_form_load(
        &mut self,
        load: FormLoad<Self::Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_pending_form_load(None);
        self.load_form_entry(load.entry, window, cx);
        self.apply_form_focus(load.focus);
        cx.notify();
    }

    fn apply_form_focus(&mut self, focus: FormLoadFocus) {
        match focus {
            FormLoadFocus::Form => {
                self.set_focus_area(Self::form_focus());
                self.set_editing_field(false);
            }
            FormLoadFocus::List => {
                self.set_focus_area(Self::list_focus());
                self.set_editing_field(false);
            }
            FormLoadFocus::Keep => {}
        }
    }

    /// Confirm of the shared discard prompt: the parked load goes ahead.
    fn confirm_discard_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(load) = self.pending_form_load().cloned() else {
            return;
        };

        self.apply_form_load(load, window, cx);
    }

    /// Cancel of the shared discard prompt: the form, its selection and its
    /// typed text stay exactly as they were.
    fn cancel_discard_changes(&mut self, cx: &mut Context<Self>) {
        self.set_pending_form_load(None);
        cx.notify();
    }

    fn focus_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>);
    fn activate_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>);

    /// `FormGridNav`'s grid contract: indices returned by the in-crate
    /// `position()` scan are in bounds of the same `rows` value, and the
    /// in-crate `form_rows()` implementations supply only non-empty rows.
    #[expect(
        clippy::indexing_slicing,
        reason = "the row index is guarded by `row_idx + 1 < rows.len()` above; \
                  every `form_rows()` implementor returns only non-empty rows \
                  (rows are `vec!` literals or `map(|f| vec![f])`), and the \
                  `drivers_section` retain filter keeps the row's first field"
    )]
    fn move_down(&mut self) {
        let rows = self.form_rows();
        let current = self.form_field();

        for (row_idx, row) in rows.iter().enumerate() {
            if let Some(col_idx) = row.iter().position(|f| *f == current) {
                if row_idx + 1 < rows.len() {
                    let next_row = &rows[row_idx + 1];
                    let next_col = col_idx.min(next_row.len().saturating_sub(1));
                    self.set_form_field(next_row[next_col]);
                }
                return;
            }
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "the row index is guarded by `row_idx > 0` above; every \
                  `form_rows()` implementor returns only non-empty rows, so \
                  the clamped column stays in bounds of `prev_row`"
    )]
    fn move_up(&mut self) {
        let rows = self.form_rows();
        let current = self.form_field();

        for (row_idx, row) in rows.iter().enumerate() {
            if let Some(col_idx) = row.iter().position(|f| *f == current) {
                if row_idx > 0 {
                    let prev_row = &rows[row_idx - 1];
                    let prev_col = col_idx.min(prev_row.len().saturating_sub(1));
                    self.set_form_field(prev_row[prev_col]);
                }
                return;
            }
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "`col_idx` comes from `position()` over the same `rows` \
                  value, and the `col_idx > 0` check guards the subtraction"
    )]
    fn move_left(&mut self) {
        let rows = self.form_rows();
        let current = self.form_field();

        for row in &rows {
            if let Some(col_idx) = row.iter().position(|f| *f == current) {
                if col_idx > 0 {
                    self.set_form_field(row[col_idx - 1]);
                }
                return;
            }
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "`col_idx` comes from `position()` over the same `rows` \
                  value, and `col_idx + 1 < row.len()` guards the successor \
                  index"
    )]
    fn move_right(&mut self) {
        let rows = self.form_rows();
        let current = self.form_field();

        for row in &rows {
            if let Some(col_idx) = row.iter().position(|f| *f == current) {
                if col_idx + 1 < row.len() {
                    self.set_form_field(row[col_idx + 1]);
                }
                return;
            }
        }
    }

    fn move_first(&mut self) {
        let rows = self.form_rows();
        if let Some(first_row) = rows.first()
            && let Some(first_field) = first_row.first()
        {
            self.set_form_field(*first_field);
        }
    }

    fn move_last(&mut self) {
        let rows = self.form_rows();
        if let Some(last_row) = rows.last()
            && let Some(last_field) = last_row.last()
        {
            self.set_form_field(*last_field);
        }
    }

    fn tab_next(&mut self) {
        let rows = self.form_rows();
        let current = self.form_field();
        let mut found_current = false;

        for row in &rows {
            for field in row {
                if found_current {
                    self.set_form_field(*field);
                    return;
                }
                if *field == current {
                    found_current = true;
                }
            }
        }

        self.move_first();
    }

    fn tab_prev(&mut self) {
        let rows = self.form_rows();
        let current = self.form_field();
        let mut prev_field: Option<Self::FormField> = None;

        for row in &rows {
            for field in row {
                if *field == current {
                    if let Some(prev) = prev_field {
                        self.set_form_field(prev);
                    } else {
                        self.move_last();
                    }
                    return;
                }
                prev_field = Some(*field);
            }
        }
    }

    fn enter_form(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.set_focus_area(Self::form_focus());
        self.set_form_field(Self::first_form_field());
        self.set_editing_field(false);
    }

    fn exit_form(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.set_focus_area(Self::list_focus());
        self.set_editing_field(false);
    }

    fn handle_editing_keys(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool
    where
        Self: EventEmitter<SectionFocusEvent>,
    {
        if self.focus_area() != Self::form_focus() || !self.editing_field() {
            return false;
        }

        let chord = key_chord_from_gpui(&event.keystroke);

        match (chord.key.as_str(), chord.modifiers) {
            // Escape leaves the field but stays in the form, so the typed
            // work is kept (#758). The page still gets the keyboard back from
            // the field, and a second Escape leaves the form.
            ("escape", modifiers) if modifiers == Modifiers::none() => {
                self.set_editing_field(false);
                cx.emit(SectionFocusEvent::RequestFocusReturn);
                cx.notify();
                true
            }
            ("enter", modifiers) if modifiers == Modifiers::none() => {
                self.set_editing_field(false);
                self.move_down();
                cx.notify();
                true
            }
            ("tab", modifiers) if modifiers == Modifiers::none() => {
                self.set_editing_field(false);
                self.tab_next();
                self.focus_current_field(window, cx);
                cx.notify();
                true
            }
            ("tab", modifiers) if modifiers == Modifiers::shift() => {
                self.set_editing_field(false);
                self.tab_prev();
                self.focus_current_field(window, cx);
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn validate_form_field(&mut self) {
        let rows = self.form_rows();
        let current = self.form_field();

        for row in &rows {
            if row.contains(&current) {
                return;
            }
        }

        self.set_form_field(Self::first_form_field());
    }

    /// Gives the section's list the keyboard: the list cursor is active and
    /// no form field is being edited, so the next key is a list key.
    fn focus_list(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.set_focus_area(Self::list_focus());
        self.set_editing_field(false);
        cx.notify();
    }

    /// A press on a list's background gives the list the keyboard. A button
    /// that already took the press (it prevented the default) keeps its own
    /// behaviour.
    fn focus_list_on_press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.default_prevented() {
            self.focus_list(window, cx);
        }
    }
}

pub(crate) fn create_blur_subscription<S>(
    cx: &mut Context<S>,
    input: &Entity<InputState>,
) -> Subscription
where
    S: FormSection + EventEmitter<SectionFocusEvent>,
{
    cx.subscribe(input, |this, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Blur) {
            if this.switching_input() {
                this.set_switching_input(false);
                return;
            }
            cx.emit(SectionFocusEvent::RequestFocusReturn);
        }
    })
}

/// The discard prompt every form page shares: the page supplies only its
/// title and body text.
pub(crate) fn form_discard_confirmation<S: FormSection>(
    entity: &Entity<S>,
    section: &S,
) -> Option<Confirmation> {
    section.pending_form_load()?;
    Some(Confirmation::new(
        entity,
        datatab_i18n::t!(section.discard_dialog_title()),
        datatab_i18n::t!(section.discard_dialog_body()),
        ConfirmAction::Discard,
        S::confirm_discard_changes,
        S::cancel_discard_changes,
    ))
}
