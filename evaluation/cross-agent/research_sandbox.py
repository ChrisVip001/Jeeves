"""Process isolation for frozen source research on macOS."""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path
from urllib.parse import urlsplit


SYSTEM_READS = (
    "/System",
    "/bin",
    "/sbin",
    "/usr/bin",
    "/usr/sbin",
    "/usr/lib",
    "/usr/libexec",
    "/usr/share",
    "/Library/Apple",
    "/private/var/db/dyld",
    "/private/var/select",
)


class ResearchSandbox:
    def __init__(self, scratch: Path, proxy_url: str | None, toolchain: list[Path]):
        if sys.platform != "darwin" or not Path("/usr/bin/sandbox-exec").is_file():
            raise RuntimeError("Deep Research needs the macOS benchmark sandbox")
        self.scratch = scratch.resolve(strict=True)
        self.ports = set()
        if proxy_url is not None:
            proxy = urlsplit(proxy_url)
            if proxy.scheme != "http" or proxy.hostname != "127.0.0.1" or proxy.port is None:
                raise ValueError("Research agents require a local model proxy")
            self.ports.add(proxy.port)
        self.toolchain = [path.resolve(strict=True) for path in toolchain]
        protected = (Path.home(), Path(__file__).resolve().parent, self.scratch.parent)
        for path in self.toolchain:
            if any(root == path or path in root.parents for root in protected) or protected[1] in path.parents:
                raise ValueError(f"Pass a dedicated agent installation rather than {path}")
        self.home = self.scratch / "isolated-home"
        self.tmp = self.scratch / "tmp"
        self.home.mkdir()
        self.tmp.mkdir()

    def allow_private_service(self, origin: str) -> None:
        url = urlsplit(origin)
        if (url.scheme != "http" or url.hostname not in ("127.0.0.1", "::1", "localhost")
                or url.port is None or url.username is not None or url.path not in ("", "/")
                or url.query or url.fragment):
            raise ValueError("Agent service did not report a private loopback origin")
        self.ports.add(url.port)

    def wrap(self, argv: list[str], env: dict[str, str]) -> list[str]:
        executable = shutil.which(argv[0], path=env.get("PATH"))
        if executable is None:
            raise FileNotFoundError(argv[0])
        tool = Path(executable).resolve(strict=True)
        readable = [*map(Path, SYSTEM_READS), self.scratch, tool, *self.toolchain]
        reads = " ".join(
            f'({"subpath" if path.is_dir() else "literal"} {json.dumps(str(path))})'
            for path in readable
        )
        ancestors = {parent for path in readable for parent in path.parents}
        metadata = " ".join(f"(literal {json.dumps(str(path))})" for path in sorted(ancestors))
        root = json.dumps(str(self.scratch))
        profile = "\n".join([
            "(version 1)",
            "(allow default)",
            "(deny file-read*)",
            "(deny file-write*)",
            "(deny network-outbound)",
            "(deny network-inbound)",
            "(deny appleevent-send)",
            "(deny mach-lookup)",
            "(deny process-exec)",
            f"(allow file-read-metadata {metadata})",
            f'(allow file-read* {reads} (literal "/") (literal "/dev/null") (literal "/dev/random") (literal "/dev/urandom") (literal "/private/etc/hosts") (literal "/private/etc/localtime"))',
            f'(allow file-write* (subpath {root}) (literal "/dev/null"))',
            f"(allow process-exec {reads})",
            *(f'(allow network-outbound (remote ip "localhost:{port}"))' for port in sorted(self.ports)),
            f"(allow network-outbound (remote unix-socket (subpath {root})))",
            '(allow network-inbound (local ip "localhost:*"))',
            f"(allow network-inbound (local unix-socket (subpath {root})))",
        ])
        return ["/usr/bin/sandbox-exec", "-p", profile, str(tool), *argv[1:]]
