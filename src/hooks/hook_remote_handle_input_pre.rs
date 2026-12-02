fn hook_remote_handle_input_pre() -> std::ops::ControlFlow<()> {
    if crate::game::autosave::rreturn::is_scrubbing() {
        return std::ops::ControlFlow::Break(());
    }
    std::ops::ControlFlow::Continue(())
}
