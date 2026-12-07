fn hook_tick_local_hand_pre() -> std::ops::ControlFlow<Result<()>> {
    if crate::game::autosave::rreturn::is_scrubbing() {
        return std::ops::ControlFlow::Break(Ok(()));
    }
    std::ops::ControlFlow::Continue(())
}
