fn hook_close_world_pre(game: &mut Game<'_>) {
    crate::game::autosave::rreturn::on_client_world_closing_flush_scrub(game);
}
