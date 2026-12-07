fn hook_native_world_saved(game: &mut Game<'_>) {
    crate::game::autosave::rreturn::on_world_saved_flush_scrub(game);
}
