use super::*;
use datatab_components::controls::InputEvent;

#[::core::prelude::v1::test]
fn typing_a_name_clears_only_the_name_required_message() {
    let mut cx = TestAppContext::single();
    let _host = init_form_test_runtime(&mut cx);
    let state = test_app_state(
        &mut cx,
        SecretStoreFixture::new(PasswordSaveOutcome::Success),
    );
    let window = open_new_profile_window(state, &mut cx);
    let name_required = datatab_i18n::t!("form.validation.connection_name_required");

    // Save with no name and no path: the banner holds both messages.
    let other = window
        .update(&mut cx, |manager, window, cx| {
            manager.form.input_name.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            manager
                .form
                .driver_inputs
                .get("path")
                .expect("SQLite path input")
                .update(cx, |input, cx| input.set_value("", window, cx));
            assert!(!manager.validate_form(true, cx));
            assert!(
                manager.validation_errors.contains(&name_required),
                "an empty name is refused: {:?}",
                manager.validation_errors
            );
            let other = manager
                .validation_errors
                .iter()
                .find(|error| error.as_str() != name_required.as_str())
                .cloned()
                .expect("the empty path is reported too");

            // Typing a name emits Change; the event is handled after this update.
            manager.form.input_name.update(cx, |input, cx| {
                input.set_value("typed name", window, cx);
                cx.emit(InputEvent::Change);
            });
            other
        })
        .expect("form window stays available");
    cx.run_until_parked();

    window
        .update(&mut cx, |manager, window, cx| {
            assert!(
                !manager.validation_errors.contains(&name_required),
                "the name message clears once a name is typed: {:?}",
                manager.validation_errors
            );
            assert!(
                manager.validation_errors.contains(&other),
                "the other validation message stays: {:?}",
                manager.validation_errors
            );

            // Clearing the name again makes Save refuse it, with the message.
            manager.form.input_name.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            manager.save_profile(window, cx);
            assert!(manager.validation_errors.contains(&name_required));
        })
        .expect("form window stays available");

    window
        .update(&mut cx, |_, window, _| window.remove_window())
        .expect("close the test window");
}
