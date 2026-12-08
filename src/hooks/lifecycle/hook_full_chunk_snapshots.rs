fn hook_full_chunk_snapshots(
    game: &mut Game<'_>,
    chunks: &[std::sync::Arc<horizon_client::chunk::Chunk>],
) {
    crate::game::autosave::rreturn::handle_server_chunks_snapshot_or_unload(game, chunks);
}
