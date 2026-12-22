"""Offline assertions for the evaluator. No apps or model requests."""
import json
import tempfile
import unittest
from pathlib import Path

from compare import cases
from report import collect, stats, summary, validate


class Reports(unittest.TestCase):
    def test_pair_order_and_ceilings(self):
        for suite, size, limit in [("mac", 60, 90), ("arena", 26, 168)]:
            plan = list(cases(suite, []))
            self.assertEqual(len({k for k, _ in plan}), size)
            self.assertEqual(sum(s["limit"] for _, s in plan), limit)
            for index in range(0, size, 2):
                (first, a), (second, b) = plan[index:index + 2]
                self.assertEqual(a.pop("arm"), "adaptive" if index % 4 else "fixed")
                self.assertEqual(b.pop("arm"), "fixed" if index % 4 else "adaptive")
                self.assertEqual(first.rsplit("-", 1)[0], second.rsplit("-", 1)[0])
                self.assertEqual(a, b)
        with self.assertRaises(ValueError):
            list(cases("arena", ["private-level"]))

    def test_native_evidence_and_readback_bytes(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            (root / "spec.json").write_text(json.dumps(dict(
                suite="mac", app="textedit", seed=1234, arm="adaptive", hashes={}, limit=2)))
            write = dict(op="type", status="applied", captured_ms=100, submitted_ms=1600,
                         frame_ms=1750, start=1550, ms=1850, fresh=True)
            proof = dict(stage="answer", seed=1234, model="gpt-6.1-terra", app="textedit",
                         sameDocument=True, fieldMatched=True, passed=True, correctCode=True,
                         actions=[write], views=[dict(ms=50, bytes=80), dict(ms=1900, bytes=40)])
            (root / "log").write_text(
                'ADMIT {"n":1,"bytes":100}\nADMIT {"n":2,"bytes":70}\n'
                'DECISION {"ms":1500,"calls":1,"pace":"fast","via":"WebSocket"}\n'
                'DECISION {"ms":800,"calls":0,"pace":"review","via":"WebSocket"}\n'
                'METER {"totals":{"calls":2,"cached":0,"input":100,"output":20,"missing_usage":0}}\n'
                'test result: ok.\n')
            def load(**change):
                (root / "trial.json").write_text(json.dumps({**proof, **change}))
                return collect(root)
            result = summary([load()])
            self.assertEqual(result["post_input_ms"]["median"], 150)
            self.assertEqual(result["source_age_ms"]["median"], 1500)
            self.assertEqual(result["readback_bytes"], 40)
            self.assertEqual(result["usd_per_pass"], .0002)
            self.assertEqual(result["followup_ms"]["median"], 800)
            for change in (dict(actions=[write, write]), dict(seed=3214), dict(sends=1),
                           dict(actions=[dict(write, captured_ms=1601)]), dict(sameDocument=False),
                           dict(actions=[dict(write, frame_ms=1599)]), dict(correctCode=False)):
                with self.assertRaises(ValueError):
                    load(**change)
            partial = load(passed=False, correctCode=False,
                           views=proof["views"] + [dict(ms=3200, bytes=40)])
            self.assertEqual(partial["stop"], "ceiling")
            self.assertEqual(partial["image_bytes"], 120)
            self.assertIsNone(summary([partial])["usd_per_pass"])

    def test_numbers_and_coverage(self):
        self.assertEqual(stats([2, 6, None, 1, 4]), dict(n=4, median=3, p95=6, maximum=6))
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            (root / "spec.json").write_text(json.dumps(dict(
                game="desk", arm="adaptive", hashes={}, suite="arena", limit=2)))
            (root / "trial.json").write_text(json.dumps(dict(
                stage="answer", views=[dict(bytes=30), dict(bytes=40), dict(bytes=100)])))
            (root / "log").write_text(
                'ADMIT {"n":1,"bytes":200}\nADMIT {"n":2,"bytes":300}\n'
                'DECISION {"ms":123,"calls":2,"pace":"fast","via":"WebSocket"}\n'
                'METER {"totals":{"calls":2,"cached":9,"input":20,"output":1,"missing_usage":1}}\n'
                'test result: ok.\n')
            row = collect(root)
            self.assertEqual(row["image_bytes"], 70)
            self.assertEqual((row["tool_calls"], row["attempts"]), (2, 2))
            self.assertEqual((row["stop"], row["missing"]), ("ceiling", 1))
            self.assertNotIn("score", row)
            self.assertEqual(summary([row])["graded"], 0)
            (root / "official.json").write_text(json.dumps(dict(
                role="agent", mode="single", level=1, id="desk", lang="zh",
                voided=True, score=0, seed="public", **{"pass": False})))
            void = collect(root)
            self.assertIsNone(void["score"])
            self.assertEqual(summary([void])["graded"], 0)

    def test_voice_timing_and_wire_admission(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            _, spec = next(cases("response", ["voice-0-quick"]))
            spec["hashes"] = {"helper": "same", "weekday.aiff": "speech"}
            (root / "spec.json").write_text(json.dumps(spec))
            (root / "log").write_text(
                'ADMIT {"n":1,"bytes":0}\nADMIT {"n":2,"bytes":70}\n'
                'DECISION {"ms":32,"calls":1,"pace":"fast","via":"WebSocket","images":2}\n'
                'METER {"totals":{"calls":1,"input":10,"cached":0,"output":8,"missing_usage":0}}\n'
                'test result: ok.\n')
            voice = dict(end_ms=1000, transcribed_ms=1620, view_sent_ms=1650, decision_ms=1682)
            step = dict(op="type", status="applied", captured_ms=1601, submitted_ms=1699,
                        first_submitted_ms=1690, frame_ms=1710, fresh=True, ms=1750, spoken=voice)
            proof = dict(app="calendar", stage="answer", model="gpt-6.1-terra", seed=spec["seed"],
                         sameDocument=True, fieldMatched=True, passed=True, actions=[step],
                         views=[dict(ms=1640, bytes=40)])
            def load():
                (root / "trial.json").write_text(json.dumps(proof))
                return collect(root)
            row = load()
            self.assertEqual((row["attempts"], row["upgrades"], row["model_requests"]), (2, 1, 1))
            self.assertEqual((row["voice_ms"], row["transcription_ms"], row["native_ms"]), (690, 620, 8))
            self.assertEqual((row["images"], row["image_bytes"]), (2, 40))
            self.assertEqual(summary([row])["voice_ms"]["median"], 690)
            validate([row])
            with self.assertRaises(ValueError):
                validate([row, dict(row, admitted=[3, 4], hashes={"helper": "other"})])
            voice["end_ms"] = 1720
            with self.assertRaises(ValueError):
                load()

    def test_form_and_still_require_real_step_evidence(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            (root / "log").write_text(
                'ADMIT {"n":1,"bytes":70}\n'
                'DECISION {"ms":32,"calls":1,"pace":"fast","via":"WebSocket"}\n'
                'METER {"totals":{"calls":1,"input":10,"cached":0,"output":8,"missing_usage":0}}\n'
                'test result: ok.\n')
            steps = [dict(op="type", status="applied", captured_ms=150, submitted_ms=i,
                          frame_ms=i + 50, fresh=True) for i in range(200, 800, 100)]
            proof = dict(stage="answer", model="gpt-6.1-terra", sameDocument=True, fieldMatched=True,
                         correctCode=True, passed=True, views=[dict(ms=145, bytes=40)])
            def load(name, action):
                _, spec = next(cases("response", [name]))
                (root / "spec.json").write_text(json.dumps(dict(spec, hashes={})))
                (root / "trial.json").write_text(json.dumps(dict(
                    proof, app=spec["app"], seed=spec["seed"], actions=[action])))
                return collect(root)
            seq = dict(op="sequence", steps=steps, status="applied", submitted_ms=700)
            self.assertEqual(load("form-0-low", seq)["sequence_ms"], 500)
            steps[1]["frame_ms"] = 401
            with self.assertRaises(ValueError):
                load("form-0-low", seq)
            still = dict(op="type", status="applied", submitted_ms=300, ms=370, fresh=True,
                         still_requested_ms=310, still_received_ms=360)
            with self.assertRaises(ValueError):
                load("background-0", still)
            proof.update(collapsed=True, covered=True, foregroundIntact=True)
            self.assertEqual(load("background-0", still)["still_ms"], 60)
            still["still_requested_ms"] = 289
            with self.assertRaises(ValueError):
                load("background-0", still)

    def test_pairing_and_attempts(self):
        left = dict(pair="same", arm="fixed", admitted=[1], seed="s", hashes={"bin": "abc"})
        right = dict(left, arm="adaptive", admitted=[2])
        validate([left, right])
        for change in ({"admitted": [1]}, {"seed": "other"}, {"hashes": {}}, {"arm": "fixed"}):
            with self.assertRaises(ValueError):
                validate([left, {**right, **change}])
        with self.assertRaises(ValueError):
            validate([left])


if __name__ == "__main__":
    unittest.main()
