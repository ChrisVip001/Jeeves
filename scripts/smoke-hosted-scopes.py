"""Exercise real control-plane provisioning and Runtime state on an explicitly selected cluster."""
import argparse
import contextlib
import json
from pathlib import Path
import re
import subprocess
import urllib.error
import urllib.request
import uuid

ROOT = Path(__file__).resolve().parents[1]
OWNERS = ["u-100000000001", "u-100000000002"]


@contextlib.contextmanager
def listener(command, pattern):
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as child:
        try:
            for line in child.stdout:
                match = re.search(pattern, line)
                if match:
                    yield "http://127.0.0.1:" + match[1]
                    break
                print(line.strip(), flush=True)
            else:
                raise RuntimeError("listener failed to start")
        finally:
            child.terminate()


def check(base, owner, marker=None):
    data = json.dumps({"patch": {"consolidateEvery": marker}}).encode() if marker else None
    request = urllib.request.Request(base + "/api/config", data=data, headers={
        "Authorization": "Bearer fixture-" + owner, "Content-Type": "application/json",
    })
    with urllib.request.urlopen(request, timeout=20) as response:
        result = json.load(response)
    if data is None:
        return result["config"]["consolidateEvery"]


def run(args):
    ns = "jeeves-smoke-" + uuid.uuid4().hex[:10]
    kubectl = ["kubectl", "--kubeconfig", args.kubeconfig]
    def kube(*command):
        subprocess.run(kubectl + list(command), check=True, timeout=360)
    kube("create", "namespace", ns)
    try:
        with listener(kubectl + ["proxy", "--port=0"], r"127\.0\.0\.1:(\d+)") as api:
            subprocess.run(["go", "test", "-count=1", "-run", "^TestProvisionIndependentScopes$",
                            "./products/agent-server/control-plane", "-args", "-local-api", api,
                            "-scope-namespace", ns, "-scope-image", args.image], cwd=ROOT, check=True)
        def ready(owner):
            kube("-n", ns, "rollout", "status", "deployment/" + owner, "--timeout=5m")
        def forward(owner):
            return listener(kubectl + ["-n", ns, "port-forward", "service/" + owner, ":7777"], r"127\.0\.0\.1:(\d+)")
        for index, owner in enumerate(OWNERS):
            ready(owner)
            with forward(owner) as base:
                check(base, owner, 61 + index)
                assert check(base, owner) == 61 + index
                try:
                    check(base, OWNERS[1-index])
                except urllib.error.HTTPError as error:
                    assert error.code in (401, 403), error.code
                else:
                    raise AssertionError("peer credential accepted")
        kube("-n", ns, "delete", "pod", "-l", "jeeves/user=" + OWNERS[0], "--wait=true")
        for index, owner in enumerate(OWNERS):
            ready(owner)
            with forward(owner) as base:
                assert check(base, owner) == 61 + index
        print("PASS two provisioned scopes, distinct credentials and PVCs, replacement retained state")
    finally:
        kube("delete", "namespace", ns, "--wait=false")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True)
    parser.add_argument("--image", required=True)
    run(parser.parse_args())
