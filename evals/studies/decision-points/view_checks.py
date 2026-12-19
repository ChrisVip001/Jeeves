"""Optional post-run diagnostic for Django 11133. Never included in model inputs."""


def cases():
    data = memoryview(b"0123456")
    return {"middle": data[1:4], "stride": data[::2], "empty": data[2:2]}


def check(encode):
    return {name: encode(view) == view.tobytes() for name, view in cases().items()}


if __name__ == "__main__":
    # The evaluator feeds this file to Python on stdin in a fresh isolated checkout.
    import json
    from django.conf import settings

    settings.configure(DEFAULT_CHARSET="utf-8")
    from django.http import HttpResponse

    results = check(lambda view: HttpResponse(view).content)
    print(json.dumps(results, sort_keys=True))
    raise SystemExit(0 if all(results.values()) else 1)
