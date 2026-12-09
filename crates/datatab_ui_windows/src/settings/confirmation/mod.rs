use super::{ActiveSettingsSection, SettingsCoordinator};
use datatab_components::actions::Cancel;
use datatab_components::controls::Button;
use datatab_components::icons::AppIcon;
use datatab_components::modals::modal::{Modal, ModalFocus};
use datatab_components::primitives::Text;
use datatab_components::tokens::ModalMetrics;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, FocusHandle, Window, div};
use std::rc::Rc;

pub(crate) const CANCEL_ID: &str = "settings-confirm-cancel";
pub(crate) const CONFIRM_ID: &str = "settings-confirm-accept";

pub(super) enum ConfirmAction {
    Delete,
    Discard,
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct Confirmation {
    title: String,
    body: String,
    action: ConfirmAction,
    confirm: Handler,
    cancel: Handler,
}

impl Confirmation {
    pub(super) fn new<T: 'static>(
        entity: &Entity<T>,
        title: String,
        body: String,
        action: ConfirmAction,
        confirm: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
        cancel: fn(&mut T, &mut Context<T>),
    ) -> Self {
        let confirm_entity = entity.clone();
        let cancel_entity = entity.clone();
        Self {
            title,
            body,
            action,
            confirm: Rc::new(move |window, cx| {
                confirm_entity.update(cx, |section, cx| confirm(section, window, cx));
            }),
            cancel: Rc::new(move |_, cx| {
                cancel_entity.update(cx, cancel);
            }),
        }
    }
}

pub(super) struct ConfirmationFocus {
    modal: ModalFocus,
    cancel: FocusHandle,
    open: bool,
    previous_focus: Option<FocusHandle>,
    check_restored_focus: bool,
}

impl ConfirmationFocus {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            modal: ModalFocus::new(cx),
            cancel: cx.focus_handle(),
            open: false,
            previous_focus: None,
            check_restored_focus: false,
        }
    }

    fn close(&mut self, cx: &mut App) {
        self.open = false;
        self.previous_focus = None;
        self.check_restored_focus = true;
        self.modal.restore(cx);
    }

    fn close_during_render(&mut self, window: &mut Window, cx: &mut App) {
        if !self.open {
            return;
        }

        // Once this frame drops the modal, ModalFocus's deferred restore
        // can no longer tell whether the focused control was inside it.
        if let Some(previous) = self.previous_focus.take()
            && self.modal.handle().contains_focused(window, cx)
        {
            previous.focus(window, cx);
        }
        self.close(cx);
    }
}

impl SettingsCoordinator {
    pub(super) fn confirmation_blocks_keys(&self, cx: &Context<Self>) -> bool {
        self.confirmation_focus.open || self.pending_confirmation(cx).is_some()
    }

    fn pending_confirmation(&self, cx: &Context<Self>) -> Option<Confirmation> {
        if self.pending_close_confirm {
            return Some(Confirmation::new(
                &cx.entity(),
                datatab_i18n::t!("settings.discard.title"),
                crate::labels::settings_close_discard_body(),
                ConfirmAction::Discard,
                Self::confirm_close,
                Self::cancel_close,
            ));
        }

        if let Some(target) = self.pending_section_confirm {
            let section_name = Self::section_display_name(target);
            return Some(Confirmation::new(
                &cx.entity(),
                datatab_i18n::t!("settings.discard.title"),
                crate::labels::settings_discard_body(&section_name),
                ConfirmAction::Discard,
                Self::confirm_section_transition,
                Self::cancel_section_transition,
            ));
        }

        match &self.active_section_entity {
            ActiveSettingsSection::Proxies(section) => section.read(cx).confirmation(section, cx),
            ActiveSettingsSection::SshTunnels(section) => {
                section.read(cx).confirmation(section, cx)
            }
            ActiveSettingsSection::Services(section) => section.read(cx).confirmation(section),
            ActiveSettingsSection::AuthProfiles(section) => {
                section.read(cx).confirmation(section, cx)
            }
            ActiveSettingsSection::Hooks(section) => section.read(cx).confirmation(section, cx),
            #[cfg(feature = "mcp")]
            ActiveSettingsSection::McpClients(section) => section.read(cx).confirmation(section),
            #[cfg(feature = "mcp")]
            ActiveSettingsSection::McpRoles(section) => section.read(cx).confirmation(section),
            #[cfg(feature = "mcp")]
            ActiveSettingsSection::McpPolicies(section) => section.read(cx).confirmation(section),
            _ => None,
        }
    }

    pub(super) fn render_confirmation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(confirmation) = self.pending_confirmation(cx) else {
            self.confirmation_focus.close_during_render(window, cx);
            if std::mem::take(&mut self.confirmation_focus.check_restored_focus) {
                let settings = cx.entity();
                // The confirmed action can remove the control that had focus.
                // Check after rendering the updated Settings content.
                window.on_next_frame(move |window, cx| {
                    let settings = settings.read(cx);
                    let root = settings.focus_handle.clone();
                    if !settings.confirmation_focus.open && !root.contains_focused(window, cx) {
                        root.focus(window, cx);
                    }
                });
            }
            return None;
        };
        let focus = &mut self.confirmation_focus;
        if !focus.open {
            focus.previous_focus = window.focused(cx);
            focus.modal.focus(Some(&focus.cancel), window, cx);
            focus.open = true;
        }

        let close_after = |handler: Handler| {
            let settings = cx.entity();
            move |window: &mut Window, cx: &mut App| {
                settings.update(cx, |settings, cx| {
                    settings.confirmation_focus.close(cx);
                    cx.notify();
                });
                handler(window, cx);
            }
        };

        let cancel = close_after(confirmation.cancel.clone());
        let escape = close_after(confirmation.cancel);
        let confirm = close_after(confirmation.confirm);
        let (header_icon, confirm_label) = match confirmation.action {
            ConfirmAction::Delete => (
                AppIcon::Delete,
                datatab_i18n::t!("modals.delete_confirm.confirm"),
            ),
            ConfirmAction::Discard => (
                AppIcon::TriangleAlert,
                datatab_i18n::t!("document.object_browser.editor.footer.discard"),
            ),
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(ModalMetrics::FOOTER_GAP)
            .child(
                Button::new(CANCEL_ID, datatab_i18n::t!("modals.delete_confirm.cancel"))
                    .secondary()
                    .focus_handle(&focus.cancel)
                    .on_click(move |_, window, cx| cancel(window, cx)),
            )
            .child(
                Button::new(CONFIRM_ID, confirm_label)
                    .danger()
                    .on_click(move |_, window, cx| confirm(window, cx)),
            );

        // These prompts keep their original click-outside policy. Route the
        // modal keymap's Cancel here without enabling Modal's backdrop close.
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_action(move |_: &Cancel, window, cx| escape(window, cx))
                .child(
                    Modal::new(confirmation.title)
                        .danger()
                        .icon(header_icon)
                        .block_scroll()
                        .focus_handle(focus.modal.handle())
                        .body(Text::body(confirmation.body))
                        .footer(footer),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
