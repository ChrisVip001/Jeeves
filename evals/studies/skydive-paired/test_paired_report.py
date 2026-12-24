"""Offline tests with invented events. No browser, network or model."""
import json
from pathlib import Path
import tempfile
import unittest

from paired_report import check_followup, ledger_check, verify


def write(path, value):
    path.write_text(json.dumps(value))


class TournamentAudit(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name) / "match"
        self.root.mkdir()
        self.ledger = self.root.parent / "ledger"
        write(self.ledger, 5)
        pre = self.root.parent / "setup" / "probe"
        pre.mkdir(parents=True)
        write(pre / "spec.json", {"limit": 1})
        (pre / "log").write_text('ADMIT {"n": 1, "bytes": 0}\n')
        build = dict(mini="unchanged")
        write(self.root / "build.json", build)
        for i, arm in enumerate(("mini", "jeeves")):
            path = self.root / ("stop-" + arm)
            path.mkdir()
            write(path / "spec.json", dict(game="stop", arm=arm, limit=2, hashes=build, model="same"))
            score = 250 + 5 * i
            rows = [{"level": j, "score": score, "seed": "live-01", "voided": False, "pass": False}
                    for j in range(1, 6)]
            write(path / "official.json",
                  dict(id="stop", mode="ladder", seed="live-01", role="agent", lang="en",
                       complete=True, version="test", valid=5, initialLevel=1, passed=0,
                       rounds=rows, average=score))
            write(path / "trial.json", dict(
                stage="scored", started=128, stopped=None, resolution=[1280, 800], language="en", prompt_sha="prompt",
                interval_ms=85, model="same", chromium="test", asr="on-device", vad="local",
                version="test", seeds=["live-01"] * 5, score=score, flags=[], rounds=[score] * 5,
                frames=600, max_frame_gap_ms=90, page_audio_blocks=20, voiced=2, captions=[],
                actions=[dict(t=120, end=125, verb="click")], elapsed=51000, notes=[]))
            output = dict(input=500, output=20, cached=100, reasoning=0, ms=90, via="WebSocket")
            if arm == "mini":
                output.update(effort="none")
            else:
                output.update(pace="fast", calls=1)
            log = [f'ADMIT {json.dumps(dict(n=2*i+j, bytes=b))}' for j, b in [(2, 0), (3, 5000)]]
            log.append(("PEER " if not i else "DECISION ") + json.dumps(output))
            (path / "log").write_text("\n".join(log))

    def test_no_imputation_and_all_debits_count(self):
        with self.assertRaises(FileNotFoundError):
            verify(self.root)
        report = verify(self.root, partial=True)
        self.assertFalse(report["complete"])
        self.assertEqual(report["overall"]["difference"], 5)
        self.assertEqual(report["by_arm"]["jeeves"]["tools"], 1)
        self.assertEqual(report["by_arm"]["mini"]["uncached"], 400)
        info = ledger_check(self.ledger, 5, report["runs"], self.root)
        self.assertEqual(info["phases"], {"setup": 1, "match": 4})
        with self.assertRaises(ValueError):
            ledger_check(self.ledger, 4, report["runs"], self.root)
        write(self.ledger, 6)
        with self.assertRaises(ValueError):
            ledger_check(self.ledger, 6, report["runs"], self.root)

    def test_followup_requires_new_debits_and_unchanged_tasks(self):
        first = verify(self.root, partial=True)
        later = verify(self.root, partial=True)
        first["build"]["rust"], later["build"]["rust"] = "one", "two"
        with self.assertRaisesRegex(ValueError, "after the series"):
            check_followup(first, later)
        for row in later["runs"]:
            row["first_wire"] += 5
            row["last_wire"] += 5
        self.assertEqual(check_followup(first, later)["primary_binary"], "one")
        later["build"]["mini"] = "other"
        with self.assertRaisesRegex(ValueError, "upstream"):
            check_followup(first, later)
        later["build"]["mini"] = "unchanged"
        later["runs"][1]["limit"] += 1
        with self.assertRaisesRegex(ValueError, "changed limit"):
            check_followup(first, later)

    def test_drift_score_and_unresolved_receipts_fail_closed(self):
        path = self.root / "stop-jeeves"
        original = json.loads((path / "trial.json").read_text())
        for field, value in [("prompt_sha", "extra"), ("language", "zh"),
                             ("score", 256), ("interval_ms", 50)]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                write(path / "trial.json", {**original, field: value})
                verify(self.root, partial=True)
        write(path / "trial.json", original)
        write(path / "receipt.json", {"status": "pending"})
        with self.assertRaises(ValueError):
            verify(self.root, partial=True)

    def test_same_seed_cannot_hide_a_different_round(self):
        path = self.root / "stop-mini" / "official.json"
        raw = json.loads(path.read_text())
        raw["rounds"][2]["key"] = "other task"
        write(path, raw)
        with self.assertRaisesRegex(ValueError, "task_sha256"):
            verify(self.root, partial=True)

    def test_interrupted_response_requires_an_unfinished_request(self):
        folder = self.root / "stop-jeeves"
        path = folder / "trial.json"
        raw = json.loads(path.read_text())
        raw.update(stopped={"reason": "answer", "t": 245},
                   notes=[{"answer": "model response was interrupted: request timed out."}])
        write(path, raw)
        self.assertEqual(verify(self.root, partial=True)["by_arm"]["jeeves"]["stopped"], {"answer": 1})
        # Keep the same number of debits, but count a second nonempty request.
        log = folder / "log"
        log.write_text(log.read_text().split("\n", 1)[1].replace('"n": 5', '"n": 4')
                       + '\nADMIT {"n": 5, "bytes": 5000}\n')
        arm = verify(self.root, partial=True)["by_arm"]["jeeves"]
        self.assertEqual((arm["stopped"], arm["unfinished"]), ({"transport": 1}, 1))

    def test_a_final_answer_at_the_limit_is_still_an_answer(self):
        path = self.root / "stop-jeeves" / "trial.json"
        raw = json.loads(path.read_text())
        raw.update(stopped={"reason": "answer", "t": 245}, notes=[{"answer": "Done"}])
        raw["actions"].extend([{"t": 200, "end": 210, "verb": "click"}, {"t": 245, "verb": "move"}])
        write(path, raw)
        arm = verify(self.root, partial=True)["by_arm"]["jeeves"]
        self.assertEqual(arm["stopped"], {"answer": 1})
        self.assertEqual((arm["gaps"], arm["within_second"], arm["p90_gap_ms"]), (1, 1, 80))
        self.assertEqual((arm["controls"], arm["rejected"], arm["unsettled"]), (2, 0, 1))
        raw["notes"][0]["answer"] = "request was not sent"
        write(path, raw)
        self.assertEqual(verify(self.root, partial=True)["by_arm"]["jeeves"]["stopped"], {"ceiling": 1})
        raw["actions"][1]["t"] = 124
        write(path, raw)
        with self.assertRaisesRegex(ValueError, "clock mismatch"):
            verify(self.root, partial=True)

    def test_retry_must_be_empty_and_keep_the_same_spec(self):
        original = self.root / "stop-mini"
        path = self.root / "stop-mini-not-started"
        path.mkdir()
        (path / "log").write_text("PEER_FAILURE 1 Disconnected")
        (path / "spec.json").write_text((original / "spec.json").read_text())
        initial = dict(views=[{}], actions=[], started=None, stage="no_start")
        write(path / "trial.json", initial)
        self.assertEqual(verify(self.root, partial=True)["overall"]["difference"], 5)
        for patch in [dict(started=1234), dict(actions=[{}]), dict(stage="scored")]:
            write(path / "trial.json", {**initial, **patch})
            with self.assertRaisesRegex(ValueError, "cannot replace"):
                verify(self.root, partial=True)
        write(path / "trial.json", initial)
        write(path / "spec.json", dict(game="stop", model="different"))
        with self.assertRaisesRegex(ValueError, "cannot replace"):
            verify(self.root, partial=True)

    def test_overlap_and_fallback_are_visible(self):
        path = self.root / "stop-mini" / "log"
        text = path.read_text().replace("WebSocket", "HTTP/SSE")
        path.write_text(text)
        result = verify(self.root, partial=True)
        self.assertIsNone(result["sensitivity"]["same_transport"])
        self.assertEqual(result["overall"]["wins"], 1)
        path.write_text(text.replace('"n": 2', '"n": 4').replace('"n": 3', '"n": 5'))
        with self.assertRaises(ValueError):
            verify(self.root, partial=True)
        with self.assertRaises(ValueError):
            ledger_check(self.ledger, 5, result["runs"], self.root)


if __name__ == "__main__":
    unittest.main()
