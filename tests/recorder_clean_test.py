#!/usr/bin/env python3
"""Behavioral tests for the recorder's echo-cancellation post-processing."""

import contextlib
import importlib.util
import io
import resource
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np


MODULE_PATH = Path(__file__).parents[1] / "tools" / "recorder" / "clean.py"
SPEC = importlib.util.spec_from_file_location("recorder_clean", MODULE_PATH)
clean = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(clean)


def peak_rss_bytes():
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return peak if sys.platform == "darwin" else peak * 1024


class ResidualSuppressionTest(unittest.TestCase):
    def test_silent_echo_reference_preserves_the_mic_signal(self):
        rng = np.random.default_rng(2)
        mic = rng.normal(0, 0.01, 10_003).astype(np.float32)

        output = clean.residual_suppression(
            mic, np.zeros_like(mic), rate=8_000
        )

        np.testing.assert_allclose(output, mic, rtol=1e-5, atol=1e-7)

    def test_long_audio_uses_bounded_working_memory(self):
        rate = 8_000
        sample_count = rate * 120
        rng = np.random.default_rng(1)
        mic = rng.normal(0, 0.01, sample_count).astype(np.float32)
        echo = rng.normal(0, 0.005, sample_count).astype(np.float32)

        output = clean.residual_suppression(mic, echo, rate)

        self.assertEqual(len(output), sample_count)
        self.assertLess(
            peak_rss_bytes(),
            240 * 1024 * 1024,
            "residual suppression materialized a full-duration spectrogram",
        )


def speech_like(rng, seconds, rate):
    """Noise with a syllable-rate envelope, which correlates like speech does."""
    t = np.arange(int(seconds * rate)) / rate
    envelope = 0.5 + 0.5 * np.sin(2 * np.pi * 4 * t) ** 2
    return (rng.normal(0, 0.1, len(t)) * envelope).astype(np.float32)


class DelayTest(unittest.TestCase):
    rate = 8_000

    def recording(self, quiet_seconds, delay_ms, noise=0.002):
        """The call starts after `quiet_seconds`; the mic hears its echo `delay_ms` later."""
        rng = np.random.default_rng(3)
        call = np.concatenate([np.zeros(quiet_seconds * self.rate, dtype=np.float32),
                               speech_like(rng, 60, self.rate)])
        shift = int(self.rate * delay_ms / 1000)
        echo = np.concatenate([np.zeros(shift, dtype=np.float32), call])[: len(call)]
        mic = 0.3 * echo + rng.normal(0, noise, len(call)).astype(np.float32)
        return mic, call

    def test_the_delay_is_read_once_the_call_talks(self):
        mic, call = self.recording(quiet_seconds=35, delay_ms=40)

        self.assertEqual(clean.find_delay(mic, call, self.rate), 320)

    def test_no_clear_peak_means_no_delay(self):
        rng = np.random.default_rng(4)
        call = speech_like(rng, 60, self.rate)
        unrelated = speech_like(np.random.default_rng(5), 60, self.rate)

        self.assertIsNone(clean.find_delay(unrelated, call, self.rate))


class CleanMicTest(unittest.TestCase):
    def run_clean(self, mic, system, rate=8_000):
        import soundfile as sf

        with tempfile.TemporaryDirectory() as folder:
            mic_path, system_path = f"{folder}/mic.wav", f"{folder}/system.wav"
            output = f"{folder}/mic_cleaned.wav"
            sf.write(mic_path, mic, rate, subtype="PCM_16")
            sf.write(system_path, system, rate, subtype="PCM_16")
            with contextlib.redirect_stdout(io.StringIO()):
                clean.clean_mic(mic_path, system_path, output)
            return sf.read(output, dtype="float32")[0]

    def test_a_system_track_that_stopped_early_keeps_the_whole_mic(self):
        rng = np.random.default_rng(6)
        mic = speech_like(rng, 40, 8_000)
        system = speech_like(rng, 10, 8_000)

        self.assertEqual(len(self.run_clean(mic, system)), len(mic))

    def test_an_empty_system_track_leaves_the_mic_as_it_was(self):
        mic = speech_like(np.random.default_rng(7), 5, 8_000)

        output = self.run_clean(mic, np.zeros(0, dtype=np.float32))

        np.testing.assert_allclose(output, mic, atol=1e-4)


if __name__ == "__main__":
    unittest.main()
