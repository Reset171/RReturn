fn hook_remote_spawn_entity_post(_val: (), game: &mut Game<'_>, id: i32) -> () {
    crate::game::autosave::rreturn::on_remote_spawn_entity_post(game, id);
}
