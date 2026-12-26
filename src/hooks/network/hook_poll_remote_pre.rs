fn hook_poll_remote_pre(game: &mut Game<'_>) -> std::ops::ControlFlow<Result<()>> {
    if crate::game::autosave::rreturn::handle_poll_remote_pre(game) {
        return std::ops::ControlFlow::Break(Ok(()));
    }
    std::ops::ControlFlow::Continue(())
}
