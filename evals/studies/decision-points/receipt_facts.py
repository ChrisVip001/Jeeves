"""Offline-only categories. Never retain a tool argument, path, output or model text."""

import re

PROGRAMS = (
    "rg", "grep", "find", "git", "ls", "pwd", "cat", "sed", "nl", "awk", "head", "tail", "wc",
    "cut", "sort", "uniq", "python", "python3", "pytest", "diff", "patch", "apply_patch", "perl",
    "cd", "test", "xargs", "echo", "printf", "less", "more", "tr", "tree", "which", "env", "bash",
)
LAUNCH = re.compile(r"(?:^|[|;&(\n])\s*(?:[\w./-]+=\S+\s+)*(?:[\w./-]*/)?([\w.-]+)(?=\s|$|[|;&)])")
ERRORS = {
    "missing": "No such file or directory",
    "permission": "Permission denied",
    "sandbox": "Operation not permitted",
    "unknown": "command not found",
    "broken_pipe": "Broken pipe",
    "option": "illegal option",
    "invalid": "invalid option",
    "usage": "usage:",
    "traceback": "Traceback (most recent call last)",
    "not_repo": "not a git repository",
}


def facts(command, body, target):
    """Indicators, not a parser. A quoted error or an example can also match."""
    programs = sorted(set(LAUNCH.findall(command)).intersection(PROGRAMS))
    return dict(
        programs=programs,
        pipeline="|" in command,
        named_target=target in command,
        log_reference="JEEVES_OUTPUTS" in command or "/outputs/" in command,
        diagnostics=[tag for tag, text in ERRORS.items() if text in body],
        lines=len(body.splitlines()),
    )
