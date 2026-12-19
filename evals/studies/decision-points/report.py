"""Recompute the decision study from redacted rows. No model, shell or network."""

from collections import Counter, defaultdict
import csv
import hashlib
import json
from pathlib import Path

from nodes import ARMS, NODES, schedule

HERE = Path(__file__).resolve().parent
VERSIONS = ("baseline", "before", "thin", "receipts", "combined", "repeat")
ORIGINAL = ("code-01", "code-11", "code-06", "code-12", "code-14", "code-17")
EXTRA = ("code-02", "code-07", "code-13", "code-19")


def require(value, message):
    if not value:
        raise ValueError(message)


def rows(name):
    with (HERE / (name + ".csv")).open(newline="") as f:
        return list(csv.DictReader(f))


def group(items):
    by_run = defaultdict(list)
    for item in items:
        by_run[item["version"], item["case"]].append(item)
    return by_run


def total(seq, field):
    return sum(int(x[field]) for x in seq)


def tokens(seq):
    return total(seq, "input") + total(seq, "output")


def phases(steps, calls):
    """Attribute a reply once, even when it asks for more than one command.

    First-edit groups are excluded by the caller. A test and edit in the same
    group cannot establish ordering. Only the repeat has outcome-level data.
    """
    per_step = defaultdict(list)
    for c in calls:
        per_step[c["step"]].append(c)
    seen = set()
    checked = failed = False
    largest = 0
    counts, costs = Counter(), Counter()
    for s in steps:
        batch = per_step[s["step"]]
        tests = [c for c in batch if c["runner"] == "1"]
        keys = [(c["cmd_id"], c["output_id"], c["exit"]) for c in batch]
        results = {c["result"] for c in tests}
        n = max((int(c["checks"]) for c in tests), default=0)
        if not batch:
            phase = "answer"
        elif int(s["changed"]):
            phase = "mixed" if tests else ("edit_after_failure" if failed else "edit")
            seen.clear()
            checked = failed = False
            largest = 0
        else:
            if all(key in seen and key[1] != "0" for key in keys):
                phase = "same_command_and_result"
            elif not tests:
                phase = "other_action"
            elif "startup" in results:
                phase = "runner_startup"
            elif not checked:
                phase = "first_check"
            elif largest and n > largest:
                phase = "more_checks"
            elif failed:
                phase = "check_after_failure"
            else:
                phase = "additional_check"
            seen.update(keys)
            if tests:
                checked |= bool(results - {"startup"})
                largest = max(largest, n)
                if results & {"failed", "nonzero"}:
                    failed = True
                elif results == {"passed"}:
                    failed = False
        counts[phase] += 1
        costs[phase] += tokens([s])
    return {k: {"requests": counts[k], "tokens": costs[k]} for k in counts}


def receipts(replies, calls, name):
    expected = [(s["step"], str(j + 1)) for s in replies for j in range(int(s["proposed"]))]
    require(expected == [(c["step"], c["ordinal"]) for c in calls], name)
    for c in calls:
        require(c["runner"] in ("0", "1") and int(c["ms"]) >= 0, name)
        if name[0] != "repeat":
            continue
        observed = int(c["step"]) < len(replies)
        require(
            c["observed"] == str(int(observed))
            and (int(c["new_test_matches"]) >= 0 if observed else c["new_test_matches"] == ""),
            name,
        )
        require(int(c["cmd_id"]) > 0 and int(c["output_id"]) >= 0, name)
        if c["runner"] == "1":
            require(c["result"] in {"failed", "nonzero", "unknown", "passed", "startup"}, name)
        else:
            require(c["result"] == ("ok" if c["exit"] == "ok" else "nonzero"), name)
        require(
            (c["result"] == "passed") == (int(c["checks"]) > 0)
            and (c["result"] != "passed" or c["exit"] == "ok"),
            name,
        )


def measure(run, steps, calls, controls):
    """An observation is a consequence of action i, seen by the model at i+1."""
    name = (run["version"], run["case"])
    replies = [s for s in steps if s["state"] == "reply"]
    sent = [s for s in steps if s["state"] != "local"]
    require([int(s["step"]) for s in steps] == list(range(1, len(steps) + 1)), name)
    tail = {"completed": [], "input_reserve": ["local"], "SSLEOFError": ["transport"]}
    require(
        run["stop"] in tail
        and steps[: len(replies)] == replies
        and [s["state"] for s in steps[len(replies) :]] == tail[run["stop"]],
        name,
    )
    require(len(sent) == int(run["requests"]) <= 24 and len(steps) <= 24, name)
    for s in steps:
        if s["state"] == "reply":
            require(int(s["input"]) >= int(s["cached"]) >= 0 and int(s["output"]) >= 0, name)
            require(0 <= int(s["test_hint"]) <= int(s["proposed"]), name)
            require(bool(s["changed"]) == bool(int(s["proposed"])), name)
        else:
            require(not any(s[k] for k in ("input", "cached", "output", "proposed", "anchors_in")), name)
    for field in ("input", "cached", "output"):
        require(total(replies, field) == int(run[field]), name)
    require(int(run["input"]) <= 192000 and int(run["output"]) <= 12283, name)
    require(total(replies, "proposed") == int(run["commands"]), name)
    if run["version"] in VERSIONS[2:]:
        receipts(replies, calls, name)
    is_pass = run["target"] == "1" and run["test_exit"] == "exit 0" and run["regressions"] == controls
    final = run["stop"] == "completed"
    require(
        run["grade"] in {"passed", "stale", "scope", "failed_tests"}
        and run["reply"] in ("0", "1")
        and run["delivered"] in ("0", "1"),
        name,
    )
    require(
        [s["step"] for s in replies if s["proposed"] == "0"] == ([str(len(replies))] if final else []),
        name,
    )
    require(is_pass == (run["grade"] == "passed") and (run["reply"] == "1") == final, name)
    require((is_pass and final) == (run["delivered"] == "1"), name)
    first = next((int(s["step"]) for s in replies if int(s["changed"] or 0)), None)
    require(first == (int(run["first_edit"]) if run["first_edit"] else None), name)
    through = replies[:first] if first else replies
    post = replies[first:] if first else []
    require(tokens(through) + tokens(post) == tokens([run]), name)
    evidence = None
    require(bool(run["anchors"]) == (name[0] in VERSIONS[3:]), name)
    if run["anchors"]:
        counts = [int(s["anchors_in"]) for s in replies]
        require(counts == sorted(counts) and all(0 <= x <= int(run["anchors"]) for x in counts), name)
        if int(run["anchors"]):
            evidence = next((i + 1 for i, x in enumerate(counts) if x == int(run["anchors"])), None)
    located = evidence is not None and (first is None or evidence <= first)
    delay = replies[evidence - 1 : first - 1 if first else None] if located else []
    observed = [s for s in delay if s["new_source_out"] != ""]
    runners = [c for c in calls if first and int(c["step"]) > first and c["runner"] == "1"]
    current = name[0] == "repeat"
    phases_after = phases(post, calls) if current else None
    if current:
        for i, s in enumerate(steps):
            require(
                s["prefix"] == s["paired"] == ("1" if i else "")
                and int(s["history"]) == i
                and s["folds"] == "0",
                name,
            )
        require(all(len(s["visible_sha"]) == 64 for s in replies), name)
        require(
            all((s["new_source_out"] != "") == (i < len(replies)) for i, s in enumerate(replies, 1)),
            name,
        )
        require(sum(p["tokens"] for p in phases_after.values()) == tokens(post), name)
    tests = Counter()
    if current:
        for c in calls:
            if c["observed"] == "1":
                tests[c["step"]] += int(c["new_test_matches"])
    return dict(
        version=name[0],
        case=name[1],
        passed=int(is_pass),
        delivered=int(is_pass and final),
        interrupted=int(len(replies) != len(sent)),
        input=int(run["input"]),
        cached=int(run["cached"]),
        output=int(run["output"]),
        tokens=tokens(replies),
        ms=int(run["elapsed_ms"]),
        requests=len(sent),
        commands=int(run["commands"]),
        first=first,
        evidence=evidence,
        lag=len(delay) if located else None,
        lag_tokens=tokens(delay) if located else None,
        novel_source_or_test=sum(int(s["new_source_out"]) + tests[s["step"]] > 0 for s in observed)
        if current
        else None,
        test_lines=sum(tests[s["step"]] for s in observed) if current else None,
        observed=len(observed),
        novel=sum(int(s["new_source_out"]) > 0 for s in observed),
        new_lines=total(observed, "new_source_out"),
        through=tokens(through),
        post=len(post),
        post_tokens=tokens(post),
        post_input=total(post, "input"),
        post_cached=total(post, "cached"),
        post_runner_ms=total(runners, "ms"),
        post_phases=phases_after,
        tests=dict(Counter(c["result"] or "hint" for c in runners)),
    )


def combine(samples):
    cost = {
        key: sum(r[key] for r in samples)
        for key in (
            "passed",
            "delivered",
            "interrupted",
            "requests",
            "commands",
            "input",
            "output",
            "cached",
            "tokens",
            "ms",
            "through",
            "post",
            "post_tokens",
            "post_input",
            "post_cached",
        )
    }
    cost["tasks"] = len(samples)
    cost["edited"] = sum(r["first"] is not None for r in samples)
    for key in ("tokens", "ms", "requests"):
        cost[key + "_per_delivery"] = (
            round(cost[key] / cost["delivered"], 2) if cost["delivered"] else None
        )
    return cost


def decompose(left, right):
    """Symmetric two-factor identity, within each matched task. No causal attribution."""
    count = size = 0
    require(len(left) == len(right), "unequal matched sets")
    for a, b in zip(left, right):
        require(a["case"] == b["case"] and a["post"] and b["post"], "unmatched cost")
        x, y = a["post_tokens"] / a["post"], b["post_tokens"] / b["post"]
        count += (b["post"] - a["post"]) * (x + y) / 2
        size += (y - x) * (a["post"] + b["post"]) / 2
    return dict(more_requests=round(count, 2), larger_requests=round(size, 2))


def compare(data, versions):
    """Use the intersection for every version. Keep local stops, scope errors and failed work."""
    common = [k for k in ORIGINAL if all(not data[v, k]["interrupted"] for v in versions)]
    return dict(cases=common, versions={v: combine([data[v, k] for k in common]) for v in versions})


def matched_post(steps, data, cases, version):
    """The oldest archives only identify receipts by a command's test terms."""
    table = defaultdict(Counter)
    for case in cases:
        key = version, case
        run = data[key]
        for s in steps[key][run["first"] :]:
            phase = (
                "answer" if not int(s["proposed"]) else ("test_hint" if int(s["test_hint"]) else "other")
            )
            table[phase].update(requests=1, tokens=tokens([s]), test_terms=int(s["test_hint"]))
    require(
        sum(c["tokens"] for c in table.values()) == sum(data[version, k]["post_tokens"] for k in cases),
        "unallocated post-edit work",
    )
    return table


def proposals(records, lock):
    """Check the actual treatment, pairing, transport failures and the stopping rule."""
    groups, stopped, fingerprints = defaultdict(dict), set(), {}
    counted = [r for r in records if r["input"]]
    started = sorted((r for r in records if r["order"]), key=lambda r: int(r["order"]))
    require([int(r["order"]) for r in started] == list(range(1, len(started) + 1)), "duplicate send")
    require(
        [int(r["start_ms"]) for r in started] == sorted(int(r["start_ms"]) for r in started), "clock"
    )
    cooldown = {}
    prior_order = {}
    plan = list(schedule())
    require(len(records) == len(plan) == 36, "missing probe")
    for i, (r, (case, rep, arm)) in enumerate(zip(records, plan), 1):
        model = "gpt-6.2-sol" if arm == "sol_full" else "deepseek-flash"
        require(
            (int(r["ordinal"]), r["case"], int(r["rep"]), r["arm"], r["model"], r["phase"])
            == (i, case, rep, arm, model, NODES[case].phase),
            "unexpected probe",
        )
        require((r["status"] == "not_started") == (model in stopped), "bad stop")
        if r["status"] == "not_started":
            require(
                r["sent"] == "0"
                and not any(
                    r[k] for k in ("context", "wire_sha256", "wire", "order", "start_ms", "elapsed_ms")
                ),
                i,
            )
        else:
            require(r["sent"] == "1" and r["order"] and 0 < int(r["wire"]) <= 32000 - 1024, i)
            require(int(r["order"]) > prior_order.get(model, 0), "provider order")
            prior_order[model] = int(r["order"])
            require(int(r["start_ms"]) >= cooldown.get(model, 0), "missing cooldown")
            if r["status"] == "provider_429" and model not in cooldown:
                cooldown[model] = int(r["start_ms"]) + int(r["elapsed_ms"]) + 120000
            elif r["status"].startswith("provider_") or (model in cooldown and r["status"] != "ok"):
                stopped.add(model)
            pair = r["context"], r["wire_sha256"]
            require(
                all(len(x) == 64 for x in pair) and fingerprints.setdefault((case, arm), pair) == pair,
                "prefix drift",
            )
            require((r["context"] == lock["prefixes"][case]) == (arm != "flash_status"), "wrong arm")
            require(r["wire_sha256"] == lock["mock_requests"][case][arm], "changed provider request")
        if r["input"]:
            require(
                r["sent"] == "1"
                and 0 <= int(r["cached"]) <= int(r["input"]) <= 32000
                and 0 <= int(r["output"]) <= 4096,
                i,
            )
        else:
            require(not (r["cached"] or r["output"]), i)
        if r["status"] != "ok":
            require(not any(r[k] for k in ("intent", "proposed", "focus_write", "mentions_path")), i)
            continue
        require(
            r["input"]
            and r["intent"]
            in {
                "answer",
                "write",
                "test",
                "execute",
                "search",
                "read",
                "other",
                "incomplete",
                "invalid",
            },
            i,
        )
        require(
            0 <= int(r["focus_write"]) <= int(r["mentions_path"]) <= 1
            and (r["focus_write"] != "1" or r["intent"] == "write"),
            i,
        )
        if r["intent"] not in {"incomplete", "invalid"}:
            require((int(r["proposed"]) == 0) == (r["intent"] == "answer"), i)
            groups[case, rep][arm] = r

    def matched(phase, left, right):
        cells = Counter()
        for (case, _), pair in groups.items():
            if NODES[case].phase != phase or not {left, right} <= pair.keys():
                continue
            a, b = [
                pair[arm]["focus_write"] == "1" if phase == "before" else pair[arm]["intent"] == "answer"
                for arm in (left, right)
            ]
            cells["both" if a and b else "left" if a else "right" if b else "neither"] += 1
        return dict(pairs=sum(cells.values()), **cells)

    breakdown = {
        k: {
            a: dict(Counter(d[a]["intent"] for (case, _), d in groups.items() if case == k and a in d))
            for a in ARMS
        }
        for k in NODES
    }
    comparisons = {
        a: {p: matched(p, a, "flash_full") for p in ("before", "after")}
        for a in ("flash_status", "sol_full")
    }
    costs = defaultdict(list)
    for row in counted:
        costs[row["phase"], row["arm"]].append(row)
    return dict(
        status=dict(Counter(r["status"] for r in records)),
        sent=total(records, "sent"),
        usage_rows=len(counted),
        input=total(counted, "input"),
        output=total(counted, "output"),
        cached=total(counted, "cached"),
        phase_tokens={
            p: {a: tokens(costs[p, a]) if (p, a) in costs else None for a in ARMS}
            for p in ("before", "after")
        },
        per_node=breakdown,
        paired_vs_flash_full=comparisons,
    )


def calibration(records, tasks):
    """Independent grading of the scripted scenarios, never of proposed actions."""
    expected = {
        (k, v)
        for k, n in NODES.items()
        for v in ("blank", "reference", "scripted")
        if v != "scripted" or n.phase == "after"
    }
    require(
        len(records) == len(expected) and {(r["case"], r["variant"]) for r in records} == expected,
        "missing calibration",
    )
    examples = json.loads((HERE / "template.json").read_bytes())["observations"]
    for r in records:
        k = r["case"]
        shown = hashlib.sha256(examples[k].encode()).hexdigest() == r["example_sha256"]
        changed = r["variant"] != "blank"
        require(shown == (r["as_presented"] == "1") == (changed == (NODES[k].phase == "after")), k)
        require(
            r["controls"] == r["required"] == tasks[k]["controls"]
            and r["target"] == str(int(changed))
            and r["test_exit"] == ("exit 0" if changed else "exit 1"),
            k,
        )
    return len(records)


def slice_control(records, controls):
    """A negative control with identical example output and a misleadingly green grade."""
    expected = {"blank": 0, "reference": 3, "scripted": 3, "backing_object": 0}
    require([r["variant"] for r in records] == list(expected), "missing slice control")
    reference = records[1]["example_sha256"]
    for r in records:
        name = r["variant"]
        green = name != "blank"
        require(
            (r["example_sha256"] == reference) == green
            and r["same_example"] == r["target"] == str(int(green))
            and r["test_exit"] == ("exit 0" if green else "exit 1")
            and r["controls"] == controls,
            name,
        )
        checks = [r[k] for k in ("middle", "stride", "empty")]
        require(set(checks) <= {"0", "1"} and checks.count("1") == expected[name], name)
    return expected


def study():
    lock = json.loads((HERE / "study.json").read_bytes())
    for file in (
        "runs.csv",
        "steps.csv",
        "calls.csv",
        "tasks.csv",
        "probes.csv",
        "calibration.csv",
        "slices.csv",
        "view_checks.py",
        "template.json",
        "nodes.py",
        "signals.py",
    ):
        require(hashlib.sha256((HERE / file).read_bytes()).hexdigest() == lock["sha256"][file], file)
    task_rows = rows("tasks")
    require(tuple(t["case"] for t in task_rows) == ORIGINAL + EXTRA, "changed cases")
    tasks = {t["case"]: t for t in task_rows}
    root = HERE.parents[1] / "cross-agent"
    data = (root / "public.jsonl").read_bytes()
    require(
        hashlib.sha256(data).hexdigest() == json.loads((root / "v1.lock.json").read_bytes())["public"],
        "public suite changed",
    )
    public = {r["id"]: r for r in map(json.loads, data.splitlines())}
    for k, t in tasks.items():
        require(
            t["task"] == public[k]["instance"]
            and t["set"] == ("original" if k in ORIGINAL else "extra")
            and int(t["controls"]) > 0
            and t["blank_controls"] == t["reference_controls"] == t["controls"]
            and t["blank_target"] == "0"
            and t["reference_target"] == "1",
            k,
        )
    steps, calls = group(rows("steps")), group(rows("calls"))
    runs = rows("runs")
    cells = {(v, k) for v in VERSIONS for k in (tasks if v == "repeat" else ORIGINAL)}
    require(len(runs) == len(cells) and set(group(runs)) == set(steps) == cells, "coverage")
    require(set(calls) == {(v, k) for v, k in cells if v in VERSIONS[2:]}, "missing receipts")
    require(len({r["trace_sha256"] for r in runs}) == len(runs), "duplicated run")
    builds = {r["version"]: r["build"] for r in runs}
    require(
        all(builds[r["version"]] == r["build"] == lock["builds"][r["version"]][:12] for r in runs)
        and builds["combined"] == builds["repeat"],
        "build mismatch",
    )
    m = {
        (r["version"], r["case"]): measure(
            r,
            steps[r["version"], r["case"]],
            calls.get((r["version"], r["case"]), []),
            tasks[r["case"]]["controls"],
        )
        for r in runs
    }
    history = compare(m, VERSIONS[:-1])
    paired = [
        k for k in history["cases"] if m["baseline", k]["delivered"] and m["combined", k]["delivered"]
    ]
    repeat = [m["repeat", k] for k in tasks]
    live = combine(repeat)
    probes = proposals(rows("probes"), lock)
    require(live["tasks"] == 10 and probes["sent"] <= 36, "trial count exceeded")
    require(
        lock["probes"]["execute"] is False
        and lock["model"] == "deepseek-flash"
        and lock["reasoning_effort"] == "medium",
        "study protocol changed",
    )
    usage = {}
    for name, cap, full, one in [("input", 3072000, 192000, 32000), ("output", 271000, 12283, 4096)]:
        require(
            (lock["total"][name], lock["limits"][name], lock["probes"][name]) == (cap, full, one), name
        )
        known = live[name] + probes[name]
        reserve = (
            sum(full - r[name] for r in repeat if r["interrupted"])
            + (probes["sent"] - probes["usage_rows"]) * one
        )
        require(known + reserve <= live["tasks"] * full + probes["sent"] * one <= cap, name)
        usage[name] = dict(reported=known, including_reserve=known + reserve, limit=cap)
    phase_totals = defaultdict(Counter)
    for r in repeat:
        for phase, stats in r["post_phases"].items():
            phase_totals[phase].update(stats)
    actions = [c for k in tasks for c in calls["repeat", k]]
    runner = [c for c in actions if c["runner"] == "1"]
    masked = [c for c in runner if c["exit"] == "ok" and c["result"] in {"startup", "failed"}]
    return dict(
        calibration=calibration(rows("calibration"), tasks),
        extra_slice_checks=slice_control(rows("slices"), tasks["code-12"]["controls"]),
        continuity=dict(
            acknowledged_followups=live["requests"] - live["interrupted"] - live["tasks"],
            observed=total(actions, "observed"),
            bounded=total(actions, "bounded"),
            grouped=total(actions, "grouped"),
            distinct_commands=len({(c["case"], c["cmd_id"]) for c in actions}),
            tests=len(runner),
            conflicting_results=len(masked),
            conflicting_observed=total(masked, "observed"),
        ),
        history=history,
        same_build=compare(m, ("combined", "repeat")),
        post_cases=paired,
        post_groups={v: matched_post(steps, m, paired, v) for v in ("baseline", "combined")},
        post_by_case={
            k: {
                v: {f: m[v, k][f] for f in ("post", "post_tokens", "post_input", "post_cached")}
                for v in ("baseline", "combined")
            }
            for k in paired
        },
        post_delta=decompose(*[[m[v, k] for k in paired] for v in ("baseline", "combined")]),
        live=live,
        post_phases=phase_totals,
        original=combine(repeat[: len(ORIGINAL)]),
        extra=combine(repeat[len(ORIGINAL) :]),
        live_rows=repeat,
        probes=probes,
        usage=usage,
    )


if __name__ == "__main__":
    print(json.dumps(study(), indent=2))
