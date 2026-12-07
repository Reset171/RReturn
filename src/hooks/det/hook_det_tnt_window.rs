fn hook_det_tnt_window_post(
    _val: (),
    game: &mut Game<'_>,
    pos: horizon_core::position::BlockPos,
) {
    crate::game::autosave::rreturn::det_tnt_on_primed(game, pos);
}
