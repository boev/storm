pub fn public_commands() -> &'static [(&'static str, &'static str)] {
    &[
        ("ai", "Start or resume a chat"),
        ("setup", "Set up AI accounts and tools"),
        ("doctor", "Check the installation"),
        (
            "update",
            "Install updates; --check only checks availability",
        ),
        ("uninstall", "Remove the owned installation"),
        ("dash", "Open the Storm dashboard"),
        ("config", "Show and edit configuration"),
        (
            "brain",
            "Ask about workspace decisions: brain ask \"question\"",
        ),
        ("access", "List credentials and pending approvals"),
        ("jobs", "Manage scheduled jobs"),
        ("skills", "Add or remove skills"),
        ("pack", "Add and remove extension packs"),
        ("models", "List available providers, models and role fit"),
    ]
}
