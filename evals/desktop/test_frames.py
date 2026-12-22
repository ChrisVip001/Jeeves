"""In-memory browser adapter checks. No browser, apps or model needed."""
import importlib.util
import unittest
from types import SimpleNamespace
from unittest.mock import patch


@unittest.skipUnless(importlib.util.find_spec("PIL") and importlib.util.find_spec("playwright"),
                     "Requires the optional Arena dependencies")
class References(unittest.TestCase):
    def setUp(self):
        from arena import Image, Trial, jpeg

        self.cards = [jpeg(Image.new("RGB", (80, 80), (k, k, k))) for k in (0, 6, 90, 180, 255)]
        self.trial = t = Trial.__new__(Trial)
        t.arm, t.onset_only = "adaptive", False
        t.pointer, t.sequence, t.views = [10, 10], 1, []
        t.sound = SimpleNamespace(blocks=4, last=1000, captions={1: {"onset_ms": 1000}}, info=dict)
        t.last_context = t.zoom = None
        t.pin, t.prior = (990, self.cards[2], t.pointer), (500, self.cards[3], t.pointer)
        t.context_uses = 0

    def observe(self, index, ms):
        import arena
        card = self.cards[index]
        self.trial.sample = lambda: (card, card, ms - 2, ms)
        with patch.object(arena, "emit") as output:
            self.trial.observe({"id": len(self.trial.views) + 1})
        return output.call_args.kwargs

    def test_selected_history_precedes_onset_and_is_bounded(self):
        from context_frames import speech_frames
        old, same, pin, future = [(t, self.cards[k], [0, 0]) for t, k in (
            (101, 3), (1404, 1), (1888, 0), (2102, 4))]
        self.assertEqual(speech_frames([old, same, pin, future], 2100), (pin, old))
        self.assertEqual(speech_frames([old, same, pin], 2110), (pin, None))
        self.assertEqual(speech_frames([old, same, pin], 2200), (None, None))

    def test_references_only_survive_new_views_after_a_wait(self):
        self.assertEqual(len(self.observe(0, 2210)["images"]), 3)
        self.assertEqual(len(self.observe(1, 3310)["images"]), 1)
        back = self.observe(3, 7200)
        self.assertEqual(len(back["images"]), 2)
        self.assertEqual(back["info"]["before_speech_reference_only"]["image_index"], 0)
        self.assertEqual(len(self.observe(4, 10330)["images"]), 3)
        self.assertEqual(len(self.observe(2, 10820)["images"]), 1)

    def test_expiration_and_fixed_baseline(self):
        self.assertEqual(len(self.observe(0, 13500)["images"]), 1)
        self.trial.arm = "fixed"
        self.assertEqual(len(self.observe(1, 2500)["images"]), 1)
