fn hook_native_client_stopping(game: &mut Game<'_>) {
    crate::game::autosave::rreturn::on_client_stopping_flush_scrub(game);
}
