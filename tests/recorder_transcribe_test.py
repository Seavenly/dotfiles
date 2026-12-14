#!/usr/bin/env python3
"""Behavioral tests for the recorder's transcript assembly, echo gate and voice prints."""

import contextlib
import importlib.util
import io
import json
import os
import stat
import sys
import tempfile
import unittest
import unittest.mock
from dataclasses import dataclass
from pathlib import Path

import numpy as np


RECORDER = Path(__file__).parents[1] / "tools" / "recorder"
sys.path.insert(0, str(RECORDER))
import voices  # noqa: E402

MODULE_PATH = RECORDER / "transcribe.py"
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


def voice(*weights):
    """A unit embedding mixing the first axes by `weights`."""
    vector = np.zeros(256)
    vector[: len(weights)] = weights
    return vector / np.linalg.norm(vector)


ME_VOICE, ALEX, SAM, ROBIN = voice(1), voice(0, 1), voice(0, 0, 1), voice(0, 0, 0, 1)


def cluster(seconds, embedding, during_call=0.0, echoed=0.0):
    return transcribe.Cluster(seconds, embedding, during_call, echoed)


class VoiceStoreTest(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.path = Path(self.folder.name) / "recorder" / "voices.json"

    def tearDown(self):
        self.folder.cleanup()

    def test_a_recording_taught_again_replaces_its_sample(self):
        store = voices.VoiceStore(self.path, "model")
        store.learn("Me", "2026-01-01_1000", voice(1, 0.2), 120)
        store.learn("Me", "2026-01-01_1000", ME_VOICE, 300)

        self.assertEqual(list(store.voices["Me"]["samples"]), ["2026-01-01_1000"])
        self.assertAlmostEqual(voices.similarity(store.prints()["Me"], ME_VOICE), 1.0)

    def test_a_print_weighs_samples_by_speech_and_keeps_the_newest(self):
        store = voices.VoiceStore(self.path, "model")
        store.learn("Me", "2026-01-01_1000", ME_VOICE, 600)
        store.learn("Me", "2026-01-02_1000", ALEX, 60)
        self.assertGreater(voices.similarity(store.prints()["Me"], ME_VOICE), 0.99)

        for day in range(voices.MAX_SAMPLES):
            store.learn("Me", f"2026-02-{day + 1:02d}_1000", ME_VOICE, 60)
        self.assertEqual(len(store.voices["Me"]["samples"]), voices.MAX_SAMPLES)
        self.assertNotIn("2026-01-01_1000", store.voices["Me"]["samples"])

    def test_the_store_is_private_and_belongs_to_one_model(self):
        store = voices.VoiceStore(self.path, "model")
        store.learn("Me", "2026-01-01_1000", ME_VOICE, 60)
        store.save()

        self.assertEqual(stat.S_IMODE(os.stat(self.path).st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(os.stat(self.path.parent).st_mode), 0o700)
        self.assertIn("Me", voices.VoiceStore.load("model", self.path).prints())
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(voices.VoiceStore.load("another model", self.path).voices, {})

    def test_a_store_that_cant_be_read_is_set_aside_not_fatal(self):
        self.path.parent.mkdir(parents=True)
        for broken in ("", "{not json", "[]", '{"version": 1, "model": "model", "voices": {"Me": 3}}'):
            self.path.write_text(broken)
            with contextlib.redirect_stdout(io.StringIO()) as output:
                store = voices.VoiceStore.load("model", self.path)
            self.assertEqual(store.voices, {}, broken)
            self.assertIn("moved them to", output.getvalue())
            self.assertEqual(self.path.with_name("voices.json.corrupt").read_text(), broken)
            self.assertFalse(self.path.exists())

    def test_forget_drops_one_sample_or_the_whole_print(self):
        store = voices.VoiceStore(self.path, "model")
        store.learn("Me", "2026-01-01_1000", ME_VOICE, 60)
        store.learn("Me", "2026-01-02_1000", ME_VOICE, 60)

        self.assertTrue(store.forget("Me", "2026-01-01_1000"))
        self.assertEqual(list(store.voices["Me"]["samples"]), ["2026-01-02_1000"])
        self.assertFalse(store.forget("Me", "2026-01-01_1000"))
        self.assertTrue(store.forget("Me"))
        self.assertEqual(store.prints(), {})

    def test_the_default_store_lives_outside_the_repository(self):
        with unittest.mock.patch.dict(os.environ, {"XDG_DATA_HOME": "/data", "REC_VOICES": ""}):
            self.assertEqual(voices.store_path(), Path("/data/dotfiles/recorder/voices.json"))


class MicSpeakerTest(unittest.TestCase):
    def test_a_remote_meeting_without_a_print_teaches_one(self):
        mic = {"SPEAKER_00": cluster(400, ME_VOICE), "SPEAKER_01": cluster(4, voice(1, 0.3))}

        naming = transcribe.name_mic_speakers(mic, True, {})

        self.assertEqual(naming.names, {"SPEAKER_00": "Me", "SPEAKER_01": "Me"})
        self.assertIs(naming.learn, mic["SPEAKER_00"])

    def test_a_speaker_whose_words_echo_the_call_is_echo(self):
        mic = {"SPEAKER_00": cluster(400, ME_VOICE), "SPEAKER_01": cluster(60, ALEX, 0.8, echoed=0.7)}

        naming = transcribe.name_mic_speakers(mic, True, {"Me": ME_VOICE})

        self.assertEqual(naming.names, {"SPEAKER_00": "Me", "SPEAKER_01": transcribe.ECHO})
        self.assertIs(naming.learn, mic["SPEAKER_00"])

    def test_mic_words_the_call_also_has_are_echo(self):
        Word = transcribe.Word
        call = [Word("So,", 1.0, 1.3, 0), Word("the", 1.3, 1.4, 0), Word("plan", 1.4, 1.8, 0)]
        mic = [Word("so", 1.2, 1.4, 0), Word("Plan.", 1.5, 1.9, 0), Word("plan", 4.0, 4.3, 1),
               Word("right", 1.4, 1.6, 0)]

        echoed = transcribe.echoed_words(mic, call)
        self.assertEqual(echoed, [True, True, False, False])

        clusters = {"SPEAKER_00": cluster(2, ALEX), "SPEAKER_01": cluster(2, ME_VOICE)}
        for word, label in zip(mic, ["SPEAKER_00", "SPEAKER_00", "SPEAKER_01", "SPEAKER_01"]):
            word.speaker = label
        transcribe.measure_echo(mic, echoed, clusters)
        self.assertEqual((clusters["SPEAKER_00"].echoed, clusters["SPEAKER_01"].echoed), (1.0, 0.0))

    def test_a_lone_common_word_that_matches_the_call_is_kept(self):
        Word = transcribe.Word
        call = [Word("yeah", 1.0, 1.2, 0), Word("totally", 1.2, 1.6, 0)]
        mic = [Word("I", 0.6, 0.7, 0), Word("yeah", 1.1, 1.3, 0), Word("think", 1.3, 1.6, 0)]

        self.assertEqual(transcribe.echoed_words(mic, call), [False, False, False])

    def test_talking_over_the_call_is_me_though_it_matches_nobody(self):
        mic = {"SPEAKER_00": cluster(400, ME_VOICE), "SPEAKER_01": cluster(50, ROBIN, during_call=0.6)}

        naming = transcribe.name_mic_speakers(mic, True, {"Me": ME_VOICE})

        self.assertEqual(naming.names, {"SPEAKER_00": "Me", "SPEAKER_01": "Me"})

    def test_crosstalk_is_measured_against_the_call(self):
        # The call talks from 10 s to 20 s.
        system = np.concatenate([silence(10), tone(10, 0.1), silence(10)])
        clusters = {"SPEAKER_00": cluster(10, ME_VOICE), "SPEAKER_01": cluster(10, ROBIN)}
        turns = [(0.0, 10.0, "SPEAKER_00"), (15.0, 25.0, "SPEAKER_01")]

        transcribe.measure_crosstalk(turns, clusters, system)

        self.assertEqual(clusters["SPEAKER_00"].during_call, 0.0)
        self.assertAlmostEqual(clusters["SPEAKER_01"].during_call, 0.5, places=2)

    def test_in_person_the_print_finds_me_among_the_room(self):
        mic = {"SPEAKER_00": cluster(500, SAM), "SPEAKER_01": cluster(200, voice(1, 0.3)),
               "SPEAKER_02": cluster(5, ROBIN)}

        naming = transcribe.name_mic_speakers(mic, False, {"Me": ME_VOICE})

        self.assertEqual(naming.names, {"SPEAKER_00": transcribe.ROOM, "SPEAKER_01": "Me",
                                        "SPEAKER_02": transcribe.ROOM})
        self.assertIsNone(naming.learn, "only remote meetings, where the mic hears only me, teach")

    def test_in_person_without_a_print_names_nobody_me(self):
        mic = {"SPEAKER_00": cluster(500, SAM), "SPEAKER_01": cluster(200, ME_VOICE)}

        naming = transcribe.name_mic_speakers(mic, False, {})

        self.assertEqual(set(naming.names.values()), {transcribe.ROOM})

    def test_a_hybrid_meeting_keeps_the_people_in_the_room(self):
        mic = {"SPEAKER_00": cluster(300, ME_VOICE), "SPEAKER_01": cluster(200, ROBIN, during_call=0.1)}

        naming = transcribe.name_mic_speakers(mic, True, {"Me": ME_VOICE})

        self.assertEqual(naming.names, {"SPEAKER_00": "Me", "SPEAKER_01": transcribe.ROOM})

    def test_a_print_that_doesnt_match_closely_teaches_nothing(self):
        close = (transcribe.PRINT_MATCH + transcribe.LEARN_MATCH) / 2
        mic = {"SPEAKER_00": cluster(300, voice(close, 0, 0, 0, (1 - close**2) ** 0.5))}

        naming = transcribe.name_mic_speakers(mic, True, {"Me": ME_VOICE})

        self.assertEqual(naming.names, {"SPEAKER_00": "Me"})
        self.assertIsNone(naming.learn)

    def test_in_a_call_the_main_mic_speaker_is_me_when_no_print_matches(self):
        mic = {"SPEAKER_00": cluster(300, ROBIN)}

        naming = transcribe.name_mic_speakers(mic, True, {"Me": ME_VOICE})

        self.assertEqual(naming.names, {"SPEAKER_00": "Me"})
        self.assertIsNone(naming.learn, "a voice unlike the print must not teach it")

    def test_speakers_are_numbered_across_both_tracks_in_time_order(self):
        words = [
            transcribe.Word("hi", 0.0, 0.5, 0, "call:SPEAKER_00"),
            transcribe.Word("hey", 1.0, 1.5, 1, "Me"),
            transcribe.Word("so", 2.0, 2.5, 2, "room:SPEAKER_01"),
            transcribe.Word("yes", 3.0, 3.5, 3, "call:SPEAKER_00"),
            transcribe.Word("ok", 4.0, 4.5, 4, "room:SPEAKER_01"),
        ]

        transcribe.number_speakers(words, fallback="Remote", keep={"Me"})

        self.assertEqual([word.speaker for word in words],
                         ["Speaker 1", "Me", "Speaker 2", "Speaker 1", "Speaker 2"])

    def test_a_few_seconds_from_the_computer_are_not_a_call(self):
        self.assertFalse(transcribe.is_call([(0.0, 3.0, "SPEAKER_00"), (60.0, 64.0, "SPEAKER_00")]))
        self.assertTrue(transcribe.is_call([(0.0, 20.0, "SPEAKER_00"), (30.0, 45.0, "SPEAKER_01")]))
        self.assertEqual(
            transcribe.describe_meeting({"Me", "Speaker 2"}, {"Speaker 1"}, on_call=False),
            "In-person meeting. In the room: Me, Speaker 2. From the computer: Speaker 1.",
        )

    def test_the_transcript_says_what_kind_of_meeting_it_was(self):
        describe = transcribe.describe_meeting
        self.assertEqual(describe({"Me"}, {"Speaker 1", "Speaker 2"}),
                         "Remote meeting. In the room: Me. On the call: Speaker 1, Speaker 2.")
        self.assertEqual(describe({"Speaker 1", "Me"}, set()),
                         "In-person meeting. In the room: Me, Speaker 1.")
        self.assertEqual(describe({"Me", "Speaker 2"}, {"Speaker 1"}),
                         "Hybrid meeting. In the room: Me, Speaker 2. On the call: Speaker 1.")
        self.assertEqual(describe({"Me"}, {"Speaker 10", "Remote", "Speaker 2"}),
                         "Remote meeting. In the room: Me. On the call: Remote, Speaker 2, Speaker 10.")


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
