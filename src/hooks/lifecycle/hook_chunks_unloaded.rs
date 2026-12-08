fn hook_chunks_unloaded(
    game: &mut Game<'_>,
    unloaded: &[std::sync::Arc<horizon_client::chunk::Chunk>],
) {
    crate::game::autosave::rreturn::handle_server_chunks_snapshot_or_unload(game, unloaded);
}
