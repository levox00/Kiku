"""Model-free checks for the native streaming worker. Run with python -B test/nemotron_turns.py."""
from pathlib import Path
import runpy
import unittest

worker = runpy.run_path(str(Path(__file__).resolve().parents[1] / "setup" / "nemotron_asr.py"))
Turn, private_text = worker["Turn"], worker["private_text"]


class Tokens:
    def __init__(self):
        self.text = ""

    def decode(self, ids, **kwargs):
        return self.text

    def detach(self):
        return self

    cpu = flatten = detach

    def tolist(self):
        return [1]


class NativeTurnTests(unittest.TestCase):
    def setUp(self):
        self.events = []
        self.tokens = Tokens()
        self.turn = Turn("1", 0, self.tokens, lambda **e: self.events.append(e))
        self.now = 0

    def feed(self, duration, active=False):
        for _ in range(duration // 20):
            self.now += 20
            self.turn.observe(self.now, active, not active)

    def transcript(self, text):
        self.tokens.text = text
        self.turn.put(self.tokens)

    def offer(self):
        self.feed(100, active=True)
        self.transcript("Did you call Luna? I mean Lu")
        self.feed(80)
        self.turn.propose()

    def test_stable_questions_without_punctuation(self):
        for text in ("Where are my keys", "How tall is the tower",
                     "Wie alt ist mein Hund", "Wo ist mein Fahrrad"):
            with self.subTest(text=text):
                self.setUp()
                self.feed(600, True)
                self.transcript(text)
                self.feed(520)
                self.turn.propose()
                self.assertFalse(self.turn.finished())
                self.feed(20)
                self.assertTrue(self.turn.finished())

    def test_incomplete_or_revised_questions_wait(self):
        for text in ("Where is the other", "Wie hoch ist der neue", "Is it ready", "Welche Farbe hat die",
                     "Where is my dog and", "What is my favorite", "Where is my dog today"):
            with self.subTest(text=text):
                self.setUp()
                self.feed(600, True)
                self.transcript(text)
                self.feed(540)
                self.turn.propose()
                self.assertFalse(self.turn.finished())
        for earlier_pause in (True, False):
            with self.subTest(earlier_pause=earlier_pause):
                self.setUp()
                self.feed(420, True)
                if earlier_pause:
                    self.feed(300)
                    self.feed(280, True)
                else:
                    self.feed(360)
                self.transcript("Where is my dog")
                self.feed(540 if earlier_pause else 180)
                self.turn.propose()
                self.assertFalse(self.turn.finished())

    def test_only_unique_repeated_word_after_explicit_repair(self):
        self.assertEqual(private_text("Which GPU? I mean GP"), "Which GPU? I mean GPU")
        self.assertEqual(private_text("Meinst du Linus? Ich meine Lin"), "Meinst du Linus? Ich meine Linus")
        for text in ("Which GPU? GP", "I mean GP", "GPU or GPS? I mean GP",
                     "Did you call Luna? I mean L", "Try something. I mean som",
                     "Did you call Luna? I mean Lu!", "Luna? I mean it. I mean Lu"):
            self.assertEqual(private_text(text), text)

    def test_prediction_promotes_only_when_exact(self):
        self.offer()
        expected = "Did you call Luna? I mean Luna"
        self.assertEqual(self.events[0]["text"], expected)
        self.assertEqual(self.turn.text, expected[:-2])
        self.transcript(expected[:-1])
        self.turn.propose()
        self.transcript(expected)
        self.assertEqual(len(self.events), 1)
        self.feed(420)
        self.assertFalse(self.turn.finished())
        self.feed(20)
        self.assertTrue(self.turn.finished())
        self.turn.complete(expected)
        self.assertEqual([e["type"] for e in self.events], ["transcription.candidate", "transcription.completed"])
        self.assertEqual(self.events[0]["audio_end_ms"], self.events[1]["audio_end_ms"])

    def test_deviation_revokes_and_never_changes_final(self):
        self.offer()
        real = "Did you call Luna? I mean Luke"
        self.transcript(real)
        self.assertEqual(self.events[-1]["type"], "transcription.candidate_revoked")
        self.turn.complete(real)
        self.assertEqual(self.events[-1]["text"], real)

    def test_stale_text_and_continuation(self):
        self.offer()
        self.feed(200)
        self.feed(120, active=True)
        self.assertEqual(self.events[-1]["type"], "transcription.candidate_revoked")
        self.feed(520)
        self.turn.propose()
        self.assertEqual(len(self.events), 2)
        self.assertFalse(self.turn.finished())
        self.transcript("Did you call Luna? I mean Lucas, wait, I mean Lara")
        self.feed(800)
        self.assertFalse(self.turn.finished())
        self.feed(20)
        self.assertTrue(self.turn.finished())

    def test_final_partial_cannot_approve_an_invented_word(self):
        self.offer()
        self.turn.complete(self.turn.text)
        self.assertEqual(self.events[-2]["type"], "transcription.candidate_revoked")
        self.assertEqual(self.events[-1]["text"], "Did you call Luna? I mean Lu")


if __name__ == "__main__":
    unittest.main()
