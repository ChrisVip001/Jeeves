"""Acceptance checks using only synthetic records. No model, display or speaker."""
import json
from pathlib import Path
import tempfile
import unittest

import field_asr
import field_voice
import latency
import mac_cues
import mandarin
import opening
import results
import rhythm


class EvidenceTests(unittest.TestCase):
    def test_sweep_excludes_late_duplicate_and_wrong_keys(self):
        starts = list(range(0, 600, 100))
        presses = [("b", 45, 52, 56), ("b", 46, 60, 61), ("space", 191, 193, 202),
                   ("b", 285, 301, 320), ("space", 555, 599, 612)]
        self.assertEqual(mac_cues.score(100, starts, presses)["hit"], 1)
        with self.assertRaisesRegex(ValueError, "receipt"):
            mac_cues.score(100, starts, [("b", 8, 295, 301)])
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            mac_cues.report([])

    def test_field_probe_counts_incorrect_and_unwanted_proposals(self):
        self.assertEqual(len(field_voice.commands()), 40)
        cases = [("地名", "把地名写成青岛", "青岛"), ("地名", "地名写成青岛？", "")]
        log = ["ready true 870", "speech 0 ready 630 把地名写成清岛。", "case 0 wrong 80",
               "speech 1 ready 570 地名写成青岛。", "case 1 wrong 66", "matched 0 wrong 2"]
        result = field_voice.voice_result(log, cases)
        self.assertEqual((result["wrong"], result["exact"]), ([0, 1], [1]))
        for rest in [log[:-1], log + [log[1]], [s.replace("1 ready", "1 hold") for s in log]]:
            with self.assertRaises(ValueError):
                field_voice.voice_result(rest, cases)

    def test_field_asr_requires_complete_inputs_and_counts_errors(self):
        cases = [("地名", "把地名写成青岛", "青岛"), ("地名", "地名写成青岛", "")]
        ids = [(voice, i) for voice in field_voice.VOICES for i in range(len(cases))]
        samples = {key: [0.0] for key in ids}
        correct = {(voice, i): cases[i][1] for voice, i in ids}
        result = field_asr.score(samples, {"exact": correct}, cases)
        self.assertEqual(result["utterances"], 14)
        self.assertEqual(result["models"]["exact"]["direct"]["exact"], 7)
        self.assertEqual(result["models"]["exact"]["direct"]["cer"], 0.0)
        self.assertEqual(result["models"]["exact"]["other"]["cer"], 0.0)
        wrong = dict(correct)
        wrong[field_voice.VOICES[0], 0] = "把地名写成清岛"
        edited = field_asr.score(samples, {"wrong": wrong}, cases)
        self.assertEqual(edited["models"]["wrong"]["direct"]["exact"], 6)
        self.assertGreater(edited["models"]["wrong"]["direct"]["cer"], 0)
        with self.assertRaises(ValueError):
            field_asr.score(samples, {"missing": {k: v for k, v in correct.items() if k != ids[-1]}}, cases)
        with self.assertRaises(ValueError):
            field_asr.score({"one": [0.0]}, {"exact": correct}, cases)

    def test_first_input_diagnostic_uses_both_versions_and_counts_failures(self):
        self.assertEqual(list(opening.plan(2)), [
            ("cups", "before"), ("cups", "after"), ("penguin", "after"), ("penguin", "before")])
        with self.assertRaises(ValueError):
            list(opening.plan(14))
        self.assertEqual(list(opening.plan(2, True)), [("cups", "settle"), ("penguin", "settle")])
        with self.assertRaisesRegex(ValueError, "environment"):
            opening.verify_sources({"voice": "a"}, {"voice": "b"})
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            spec = dict(hashes={}, arm="jeeves", opening=True, limit=2, game="cups",
                        calibrate=True, model="gpt-6.1-terra", preconnect=True)
            (root / "spec.json").write_text(json.dumps(spec))
            t = dict(actions=[dict(verb="click", t=200, end=240)], stage="calibration",
                     model=spec["model"], grant_to_ready_ms=500, started_from_menu=False,
                     prompt_sha="same", chromium="test", language="en", resolution=[1280, 800],
                     asr="local", vad="silero", interval_ms=85)
            log = 'ADMIT {"n": 1, "bytes": 0}\nADMIT {"n": 2, "bytes": 100}\nDECISION {"ms": 185}\n'
            (root / "log").write_text(log)

            def result():
                (root / "trial.json").write_text(json.dumps(t))
                return opening.trial(root, {}, "cups")

            self.assertFalse(result()["success"])
            self.assertIsNone(result()["ready_to_input_ms"])
            t["started_from_menu"] = True
            self.assertEqual(result()["grant_to_input_ms"], 700)
            (root / "log").write_text(log + 'ADMIT {"n": 3, "bytes": 100}\n')
            with self.assertRaisesRegex(ValueError, "Unexpected request"):
                result()

    def test_only_adjacent_observations_prove_absence_of_an_act_request(self):
        views = [dict(id=i, t=t) for i, t in [(1, 10), (2, 60), (4, 91), (5, 150)]]
        self.assertEqual(results.before_first_input(views, 92), dict(observations=3, no_act=1))
        with self.assertRaises(ValueError):
            results.before_first_input(views, 3)

    def test_unanswered_choices_and_late_keys_have_different_causes(self):
        choices = [dict(photo=p, good=g, ms=n) for p, g, n in [
            ("1", True, 104), ("0", False, 600), (None, False, 5000)]]
        info = results.event_details("that", [dict(events=[
            dict(type="choice", data=c) for c in choices])])
        self.assertEqual((info["no_choice"], info["incorrect_choice"]), (1, 1))
        self.assertEqual(info["selection_ms"]["p50"], 352)
        setup = dict(timing=dict(early=.25, late=.5), events=[["a", 1], ["b", 1.5]])
        events = [dict(type="setup", data=setup)]
        for kind, at in [("b", 1.25), ("a", 2), ("a", 2.001), ("c", .75)]:
            events.append(dict(type="press", data=dict(type=kind, t=at)))
        self.assertEqual(results.event_details("foley", [dict(events=events)]),
                         dict(nearest_same_kind_ms=[-250, 1000, 1001, None],
                              outside_all_windows=1, inside_wrong_kind=2, inside_right_kind=1))

    def test_offline_motif_probe_keeps_all_beats_and_intervals(self):
        want = [61, 63, 63, 69, 71]
        seq = [(i * 300, pitch - 1) for i, pitch in enumerate(want)]
        seq.insert(1, (150, 45))
        self.assertTrue(rhythm.on_beat(seq, want, True))
        self.assertFalse(rhythm.on_beat(seq, want, False))
        for extra in [(225, 45), (150, 75)]:
            self.assertFalse(rhythm.on_beat([seq[0], extra, *seq[2:]], want, True))
        for i in range(len(seq)):
            if i != 1:
                self.assertFalse(rhythm.on_beat(seq[:i] + seq[i + 1:], want, True))

    def test_recognition_events_cannot_be_paired_across_clips(self):
        pending = set()
        for i in [3, 5]:
            mandarin.d.update_pending(pending, dict(id=i, onset_ms=1))
            mandarin.d.update_pending(pending, dict(id=i, final=False))
        mandarin.d.update_pending(pending, dict(id=3, final=True))
        self.assertEqual(pending, {5})
        with self.assertRaisesRegex(ValueError, "matching onset"):
            mandarin.d.update_pending(pending, dict(id=3, final=True))
        mandarin.d.update_pending(pending, dict(id=5, final=True))
        self.assertFalse(pending)

    def test_same_voice_and_case_is_required(self):
        rows = [dict(voice="one", case="turn", characters=3, pcm_sha256="a")]
        with self.assertRaisesRegex(ValueError, "Unpaired"):
            mandarin.paired(rows, [dict(rows[0], pcm_sha256="b")])
        with self.assertRaisesRegex(ValueError, "Unpaired"):
            mandarin.paired(rows, [dict(rows[0], voice="two")])
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            mandarin.paired(rows * 136, rows * 136)

    def test_local_stop_unclear_and_noise_are_not_successful_commands(self):
        base = dict(characters=3, case="edit", utterances=1, unclear=False,
                    exact=True, errors=0, local_stop=False, first_caption_ms=100,
                    final_after_end_ms=200, onsets_ms=[10])
        data = [base, dict(base, case="stop", local_stop=True),
                dict(base, unclear=True, errors=1, exact=False),
                dict(base, characters=0, utterances=0, onsets_ms=[])]
        s = mandarin.summary(data)
        self.assertEqual((s["speech"], s["non_speech"], s["stopped"]), (3, 1, 1))
        self.assertEqual((s["eligible"], s["edits"], s["characters"]), (1, 1, 9))

    def test_failed_edit_never_counts_as_an_instant_success(self):
        row = latency.measure(dict(seed=1001, passed=False), 'ADMIT {"bytes":0}')
        self.assertFalse(row["passed"])
        self.assertNotIn("total_ms", row)
        self.assertEqual(row["attempts"], 1)

    def test_time_to_input_includes_inference_and_ends_at_submission(self):
        s = dict(end_ms=100, transcribed_ms=280, view_sent_ms=300, decision_ms=530)
        a = dict(op="type", status="applied", first_submitted_ms=550, submitted_ms=555, spoken=s)
        t = dict(passed=True, sameDocument=True, edits=1, sends=0, denied=0,
                 field="周五", actions=[a], seed=1001)
        log = 'ADMIT {"bytes":120}\nDECISION {"input":1,"output":2,"first":13}'
        row = latency.measure(t, log)
        self.assertEqual((row["total_ms"], row["decision_ms"], row["first_delta_ms"]), (450, 230, 13))
        s["transcribed_ms"] = 40
        with self.assertRaisesRegex(ValueError, "clock"):
            latency.measure(t, log)

    def test_cue_requires_one_real_key_receipt_and_valid_clocks(self):
        with tempfile.TemporaryDirectory() as root:
            p = Path(root) / "test-jeeves"
            p.mkdir()
            (p / "spec.json").write_text('{"preconnect":true}')
            (p / "log").write_text('DECISION {"ms":105,"first":90}')
            row = dict(arm="jeeves", game="test", model="gpt-6.1-terra", interval_ms=85,
                       asr="local:sensevoice-int8", resolution=[1280, 800], language="en",
                       vad="silero", start_input_ms=92)
            cue = dict(cue="tune", key="a", armed=100, matched=500, dispatch=550)
            trial = dict(grant_to_ready_ms=100, notes=[cue], actions=[], captions=[], views=[dict(id=1, t=22)],
                         stopped=None, elapsed=1100, max_audio_lag_ms=12, reordered=0)

            def check():
                (p / "trial.json").write_text(json.dumps(trial))
                return results.inspect(Path(root), row)

            with self.assertRaisesRegex(ValueError, "acknowledged"):
                check()
            trial["actions"].append(dict(verb="press", t=550, end=551, args=dict(keys=["a"])))
            self.assertEqual(check()["cue_to_input_ms"], [50])
            trial["notes"].append(cue)
            with self.assertRaisesRegex(ValueError, "two"):
                check()
            trial["notes"].pop()
            trial["captions"].append(dict(at=400, decoded=390, final=True))
            with self.assertRaisesRegex(ValueError, "precedes"):
                check()
            row["asr"] = "other"
            with self.assertRaisesRegex(ValueError, "conditions"):
                check()
