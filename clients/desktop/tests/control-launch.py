"""Verify a packaged launch without screen capture, microphone, or model traffic."""

import http.client
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import urllib.parse

app = Path(sys.argv[1]).resolve()
bin_dir = app / "Contents/Resources/bin"
helper = bin_dir / "JeevesControl.app/Contents/MacOS/JeevesControl"
assert helper.is_file()

# Verify the actual floating bar without reading window contents or sending input.
MEASURE = r"""
import AppKit
guard let owner = pid_t(CommandLine.arguments[1]),
      let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String: Any]]
else { exit(1) }
for item in windows where item[kCGWindowOwnerPID as String] as? pid_t == owner {
    guard let data = item[kCGWindowBounds as String] as? NSDictionary,
          let rect = CGRect(dictionaryRepresentation: data),
          rect.width >= 300, rect.width < 480, rect.height >= 36, rect.height <= 60 else { continue }
    for screen in NSScreen.screens {
        let area = screen.visibleFrame
        let offset = rect.minY - (CGDisplayBounds(CGMainDisplayID()).height - area.maxY)
        if abs(area.midX - rect.midX) <= 2, (0...32).contains(offset) {
            print("PASS top-center bar \(Int(rect.width)) x \(Int(rect.height)) pt, \(Int(offset)) pt from top")
            exit(0)
        }
    }
}
exit(1)
"""

with tempfile.TemporaryDirectory(prefix="test-control-") as temp:
    base = Path(temp)
    general = base / "general"
    general.mkdir()
    config = {
        "model": "different-default",
        "provider": "openai-responses",
        "auth": "none",
        "api_base": "http://127.0.0.1:1/v1",
    }
    (general / "config.json").write_text(json.dumps(config))
    env = {"HOME": temp, "JEEVES_HOME": temp, "PATH": "/bin:/usr/bin", "LANG": "en_US.UTF-8"}
    with subprocess.Popen(
        [bin_dir / "jeevesd", "--no-open", "--port", "0", "--json"],
        env=env,
        cwd=temp,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as server:
        try:
            info = json.loads(server.stdout.readline())
            url = urllib.parse.urlsplit(info["url"])
            assert url.hostname == "127.0.0.1"
            token = urllib.parse.parse_qs(url.query)["token"][0]

            def post(path, body, expected=200):
                conn = http.client.HTTPConnection("127.0.0.1", url.port, timeout=5)
                try:
                    conn.request(
                        "POST",
                        path,
                        body=json.dumps(body),
                        headers={"Content-Type": "application/json", "Authorization": "Bearer " + token},
                    )
                    response = conn.getresponse()
                    result = json.loads(response.read())
                    assert response.status == expected, (path, response.status, result.get("error"))
                    return result
                finally:
                    conn.close()

            session = post("/api/sessions", {"cwd": temp}, 201)
            path = "/api/sessions/" + session["id"]
            chosen = "fixture-selected-vision"
            result = post(path + "/config", {"key": "model", "value": chosen})
            assert result["state"]["model"] == chosen
            post(path + "/desktop", {}, 400)
            post(path + "/desktop", {"model": config["model"]}, 409)
            post(path + "/desktop", {"model": chosen, "control": True, "approve": True}, 400)
            assert post(path + "/desktop", {"model": chosen})["opened"]
            time.sleep(1.2)
            ids = subprocess.check_output(["/usr/bin/pgrep", "-P", str(server.pid), "-x", "JeevesControl"]).splitlines()
            assert len(ids) == 1
            child = subprocess.check_output(["/bin/ps", "-p", ids[0], "-o", "comm="]).decode().strip()
            assert child == str(helper), child
            subprocess.run(["/usr/bin/swift", "-e", MEASURE, ids[0]], check=True, timeout=30)
            assert post(path + "/desktop", {"model": chosen})["opened"]
            assert subprocess.check_output(
                ["/usr/bin/pgrep", "-P", str(server.pid), "-x", "JeevesControl"]
            ).splitlines() == ids
            post(path + "/desktop", {"model": "other-model"}, 409)
            assert not (general / "desktop/receipt.json").exists()
            print("PASS packaged service -> session model override -> native consent panel")
            print(
                "PASS no model 400, wrong model 409, extra controls 400, one restored panel, no action receipt before consent"
            )
            post("/api/shutdown", {})
            server.wait(timeout=5)
            time.sleep(0.25)
            assert subprocess.run(["/bin/ps", "-p", ids[0]], stdout=subprocess.DEVNULL).returncode != 0
            print("PASS quitting the isolated service closed the helper")
        finally:
            if server.poll() is None:
                server.terminate()
                server.wait(timeout=4)
