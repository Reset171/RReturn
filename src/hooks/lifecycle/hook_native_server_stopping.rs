fn hook_native_server_stopping(game: &mut Game<'_>) {
    crate::game::autosave::rreturn::on_server_stopping_flush_scrub(game);
}
