"""Write an isolated integration fixture's agent profile."""
import json
from pathlib import Path


def write_profile(home, **runtime):
    target = Path(home) / "profiles" / "jeeves.toml"
    target.parent.mkdir(parents=True, exist_ok=True)
    bundled = (Path(__file__).resolve().parents[1] / "profiles/jeeves.toml").read_text()
    fields = [f"{key} = {json.dumps(value, ensure_ascii=False)}" for key, value in sorted(runtime.items())]
    target.write_text(bundled + "\n[runtime]\n" + "\n".join(fields) + "\n")
