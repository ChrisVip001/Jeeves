"""Allowed internal crate dependencies."""

PRODUCTION = {
    "jeeves-kernel": (),
    "jeeves-models": ("jeeves-kernel",),
    "jeeves-runtime": ("jeeves-kernel",),
    "jeeves-digital": (),
    "jeeves-physical": ("jeeves-kernel", "jeeves-runtime"),
    "jeeves": (
        "jeeves-kernel",
        "jeeves-models",
        "jeeves-runtime",
        "jeeves-digital",
        "jeeves-physical",
    ),
    "jeeves-cli": ("jeeves",),
}

TEST_ONLY = {
    "jeeves-cli": ("jeeves-kernel",),
}
