fn hook_tick_client_effects_pre() -> std::ops::ControlFlow<()> {
    if crate::game::autosave::rreturn::is_scrubbing() {
        return std::ops::ControlFlow::Break(());
    }
    std::ops::ControlFlow::Continue(())
}
