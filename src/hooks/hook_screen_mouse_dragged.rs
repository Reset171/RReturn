fn hook_screen_mouse_dragged(
    game: &Game<'_>,
    canceled: &mut bool,
) {
    crate::game::autosave::rreturn::handle_screen_mouse_dragged(game, canceled);
}