fn hook_render_frame_post(game: &mut Game<'_>) {
    crate::game::autosave::rreturn::handle_frame_render_post(game);
}