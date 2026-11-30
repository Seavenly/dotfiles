#!/usr/bin/env python3
"""Behavioral tests for the recorder's transcript assembly and echo gate."""

import contextlib
import importlib.util
import io
import unittest
from dataclasses import dataclass
from pathlib import Path

import numpy as np


MODULE_PATH = Path(__file__).parents[1] / "tools" / "recorder" / "transcribe.py"
SPEC = importlib.util.spec_from_file_location("recorder_transcribe", MODULE_PATH)
transcribe = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(transcribe)

RATE = transcribe.SAMPLE_RATE


@dataclass
class Token:
    text: str
    start: float
    end: float


@dataclass
class Sentence:
    tokens: list


def tone(seconds, amplitude, frequency=220.0):
    t = np.arange(int(seconds * RATE)) / RATE
    return (amplitude * np.sin(2 * np.pi * frequency * t)).astype(np.float32)


def silence(seconds):
    return np.zeros(int(seconds * RATE), dtype=np.float32)


def span(audio, start, end):
    return audio[int(start * RATE):int(end * RATE)]


class EchoGateTest(unittest.TestCase):
    def setUp(self):
        # 0-20 s: the user talks alone. 20-40 s: a remote person talks and
        # the mic hears only their echo. 40-45 s: the remote person keeps
        # talking and the user talks over them.
        self.system = np.concatenate(
            [silence(20), tone(25, 0.1, frequency=330.0)]
        )
        echo = 0.001 * self.system
        own = np.concatenate([tone(20, 0.05), silence(20), tone(5, 0.05)])
        self.mic = own + echo

    def test_echo_during_remote_speech_is_silenced(self):
        gated, silenced = transcribe.gate_echo(self.mic, self.system)

        self.assertGreater(silenced, 15)
        np.testing.assert_array_equal(span(gated, 21, 39), 0)

    def test_the_user_talking_over_the_call_is_kept(self):
        gated, _ = transcribe.gate_echo(self.mic, self.system)

        np.testing.assert_allclose(span(gated, 40.5, 45), span(self.mic, 40.5, 45))

    def test_the_user_talking_alone_is_untouched(self):
        gated, _ = transcribe.gate_echo(self.mic, self.system)

        np.testing.assert_allclose(span(gated, 0, 19.4), span(self.mic, 0, 19.4))

    def test_quiet_speech_is_kept_while_the_call_is_silent(self):
        system = silence(30)
        mic = np.concatenate([tone(20, 0.05), tone(10, 0.0005)])

        gated, silenced = transcribe.gate_echo(mic, system)

        self.assertEqual(silenced, 0.0)
        np.testing.assert_array_equal(gated, mic)


class TranscriptAssemblyTest(unittest.TestCase):
    def test_subword_tokens_join_into_words_per_sentence(self):
        sentences = [
            Sentence([Token(" Hel", 0.0, 0.2), Token("lo", 0.2, 0.4), Token(".", 0.4, 0.5)]),
            Sentence([Token(" Bye", 1.0, 1.3)]),
        ]

        words = transcribe.words_from_sentences(sentences)

        self.assertEqual(
            [(w.text, w.start, w.end, w.sentence) for w in words],
            [("Hello.", 0.0, 0.5, 0), ("Bye", 1.0, 1.3, 1)],
        )

    def test_a_sentence_splits_where_the_speaker_changes(self):
        words = [
            transcribe.Word("we", 0.0, 0.3, 0),
            transcribe.Word("agree", 0.3, 0.8, 0),
            transcribe.Word("yes", 1.0, 1.3, 0),
            transcribe.Word("ok", 5.0, 5.3, 1),
        ]
        turns = [(0.0, 0.9, "SPEAKER_03"), (0.9, 2.0, "SPEAKER_01")]

        transcribe.assign_speakers(words, turns)
        transcribe.number_speakers(words, fallback="Remote")
        segments = transcribe.segments_from_words(words)

        self.assertEqual(
            [(s["speaker"], s["text"]) for s in segments],
            [("Speaker 1", "we agree"), ("Speaker 2", "yes"), ("Remote", "ok")],
        )

    def test_a_word_just_outside_a_turn_takes_its_speaker(self):
        words = [transcribe.Word("hm", 2.3, 2.5, 0)]

        transcribe.assign_speakers(words, [(0.0, 2.0, "SPEAKER_00")])

        self.assertEqual(words[0].speaker, "SPEAKER_00")

    def test_tracks_merge_in_time_order(self):
        me = [{"start": 1.0, "end": 2.0, "speaker": "Me", "text": "hi"}]
        them = [
            {"start": 0.0, "end": 0.5, "speaker": "Speaker 1", "text": "hello"},
            {"start": 3.0, "end": 4.0, "speaker": "Speaker 1", "text": "so"},
            {"start": 4.5, "end": 5.0, "speaker": "Speaker 1", "text": "anyway"},
        ]

        merged = transcribe.merge_segments(me, them)

        self.assertEqual(
            [(s["speaker"], s["text"]) for s in merged],
            [("Speaker 1", "hello"), ("Me", "hi"), ("Speaker 1", "so anyway")],
        )


class ArgumentTest(unittest.TestCase):
    def test_speaker_hints_pass_through(self):
        args = transcribe.parse_args(["rec", "--min-speakers", "2", "--max-speakers", "5"])

        self.assertEqual(
            transcribe.speaker_hints(args), {"min_speakers": 2, "max_speakers": 5}
        )

    def test_exact_and_ranged_speaker_counts_conflict(self):
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            transcribe.parse_args(["rec", "--speakers", "3", "--max-speakers", "4"])


if __name__ == "__main__":
    unittest.main()
