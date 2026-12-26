fn hook_complete_screenshot_pre(game: &mut Game<'_>) {
    crate::game::autosave::rreturn::intercept_thumb_screenshot_on_client(game);
}
