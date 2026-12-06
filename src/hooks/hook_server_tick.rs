fn hook_server_tick(game: &mut Game<'_>, phase: mod_api::ServerTickPhase) {
    match phase {
        mod_api::ServerTickPhase::ServerTickStart { .. } => {
            crate::game::autosave::rreturn::handle_server_tick_start(game);
        }
        mod_api::ServerTickPhase::ServerTickEnd { world_running } => {
            crate::game::autosave::rreturn::handle_server_tick(game, world_running);
        }
        _ => {}
    }
}