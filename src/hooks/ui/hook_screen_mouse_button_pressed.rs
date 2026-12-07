fn hook_screen_mouse_button_pressed(
    game: &Game<'_>,
    screen: &mod_api::ScreenView<'_>,
    button: i32,
    modifiers: u32,
    canceled: &mut bool,
) {
    let _ = modifiers;
    let [mx, my] = crate::game::autosave::rreturn::resolve_screen_mouse_pos(game, screen.mouse);
    crate::game::autosave::rreturn::handle_screen_mouse_pressed(
        game,
        button,
        mx,
        my,
        canceled,
    );
}
