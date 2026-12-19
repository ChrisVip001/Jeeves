"""Allowed internal crate dependencies."""

PRODUCTION = {
    "agent-kernel": (),
    "agent-context": ("agent-kernel",),
    "agent-protocol": (),
    "agent-models": ("agent-kernel",),
    "agent-digital": ("agent-kernel", "agent-context", "agent-protocol"),
    "agent-physical": ("agent-kernel", "agent-runtime"),
    "agent-runtime": ("agent-kernel", "agent-protocol"),
    "agent-general": ("agent-kernel", "agent-protocol", "agent-runtime"),
    "agent-personal": ("agent-kernel", "agent-protocol", "agent-runtime"),
    "agent-robot": ("agent-kernel", "agent-protocol", "agent-runtime"),
    "agent-local": ("agent-kernel", "agent-protocol", "agent-runtime", "agent-models", "agent-digital", "agent-general", "agent-personal", "agent-context"),
    "agent-device": ("agent-kernel", "agent-physical", "agent-runtime", "agent-robot"),
    "agent-cli": ("agent-local", "agent-protocol"),
}

TEST_ONLY = {
    "agent-cli": ("agent-personal", "agent-digital", "agent-kernel"),
    "agent-local": ("agent-device", "agent-physical"),
}
