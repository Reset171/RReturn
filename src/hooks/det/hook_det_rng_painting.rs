fn hook_det_rng_painting(
    game: &mut Game<'_>,
    hit: &crate::game::Hit,
    stack: &horizon_client::items::ItemStack,
) -> std::ops::ControlFlow<bool> {
    use crate::game::paintings::rreturn_paintings::PaintingsDetExt;
    game.rreturn_place_painting_det(hit, stack)
}
