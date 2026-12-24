fn hook_chunks_loaded(game: &mut Game<'_>) {
    crate::game::autosave::rreturn::handle_server_chunks_loaded(game);
}
