#!/usr/bin/env python3
"""Behavioral tests for the recorder's capture loop and device choice."""

import contextlib
import io
import queue
import sys
import tempfile
import unittest
import unittest.mock
from pathlib import Path
from types import SimpleNamespace

import numpy as np

sys.path.insert(0, str(Path(__file__).parents[1] / "tools" / "recorder"))
import devices  # noqa: E402
import record  # noqa: E402


class FakeFile:
    def __init__(self, fail_after=None):
        self.blocks, self.fail_after = [], fail_after

    def write(self, data):
        if self.fail_after is not None and len(self.blocks) >= self.fail_after:
            raise OSError(28, "No space left on device")
        self.blocks.append(data)


class Clock:
    """Advances a quarter second each time it's read."""

    def __init__(self):
        self.now = 0.0

    def __call__(self):
        self.now += 0.25
        return self.now


def args(heard=None, started=None):
    return SimpleNamespace(heard=heard, started=started)


def block(value=0.0):
    return np.full((4, 1), value, dtype=np.float32)


class CaptureTest(unittest.TestCase):
    def run_record(self, blocks, file, stop_after=None, heard=None, started=None):
        feed = queue.Queue()
        for index, item in enumerate(blocks):
            feed.put((item, None, 1000.0 + index))
        reads = []

        def stopping():
            reads.append(1)
            return stop_after is not None and len(reads) > stop_after

        with unittest.mock.patch.object(record, "POLL_SECONDS", 0):
            return record.record(file, args(heard, started), feed, stopping, clock=Clock())

    def test_blocks_are_written_and_the_first_sound_is_marked(self):
        file = FakeFile()
        with tempfile.TemporaryDirectory() as folder:
            heard = Path(folder) / "heard"
            reason = self.run_record([block(), block(0.1), block()], file, stop_after=3, heard=str(heard))
            self.assertTrue(heard.exists())
        self.assertIsNone(reason)
        self.assertEqual(len(file.blocks), 3)

    def test_the_first_samples_time_is_written_for_the_call_recorder(self):
        with tempfile.TemporaryDirectory() as folder:
            started = Path(folder) / "started"
            self.run_record([block(), block()], FakeFile(), stop_after=2, started=str(started))
            self.assertEqual(started.read_text(), "1000.000000\n")
            self.assertEqual(sorted(path.name for path in Path(folder).iterdir()), ["started"])

    def test_a_first_sample_is_dated_back_by_the_devices_latency(self):
        stamp = record.first_sample_time(SimpleNamespace(currentTime=5.25, inputBufferAdcTime=5.0), 100.0)
        self.assertEqual(stamp, 99.75)
        # A device that gives no capture time is dated by the callback.
        self.assertEqual(record.first_sample_time(SimpleNamespace(currentTime=5.0, inputBufferAdcTime=0), 100.0), 100.0)

    def test_a_device_that_stops_sending_ends_the_recording(self):
        reason = self.run_record([block(0.1)], FakeFile())

        self.assertIn("stopped sending audio", reason)

    def test_no_stall_is_called_before_the_first_block(self):
        # Waiting on macOS's microphone prompt delivers nothing at first.
        reason = self.run_record([], FakeFile(), stop_after=100)

        self.assertIsNone(reason)

    def test_a_write_error_ends_the_recording_with_its_cause(self):
        reason = self.run_record([block(0.1)] * 3, FakeFile(fail_after=1), stop_after=10)

        self.assertIn("No space left on device", reason)

    def test_an_early_end_notifies_and_exits_non_zero(self):
        stream = unittest.mock.MagicMock()
        with tempfile.TemporaryDirectory() as folder, \
                unittest.mock.patch.object(record.sd, "InputStream", return_value=stream), \
                unittest.mock.patch.object(record, "record", return_value="the device went away"), \
                unittest.mock.patch.object(record, "alert") as alert, \
                contextlib.redirect_stderr(io.StringIO()) as errors:
            status = record.main([f"{folder}/mic.wav", "--device", "1", "--label", "mic recorder"])

        self.assertEqual(status, 3)
        self.assertIn("Recording stopped early: the device went away", errors.getvalue())
        alert.assert_called_once()
        self.assertIn("The mic recorder stopped: the device went away", alert.call_args.args[1])


def device(name, inputs=1, rate=48000):
    return {"name": name, "max_input_channels": inputs, "default_samplerate": rate}


class DeviceTest(unittest.TestCase):
    listed = [device("BlackHole 2ch", 2), device("Virtual Meeting Input", 2),
              device("Built-in Speakers", 0), device("USB Microphone")]

    def choose(self, default_input):
        with unittest.mock.patch.object(devices, "inputs", return_value=[
            (index, item) for index, item in enumerate(self.listed) if item["max_input_channels"]
        ]), unittest.mock.patch.dict(sys.modules, {"sounddevice": SimpleNamespace(
            default=SimpleNamespace(device=[default_input, 2]))}):
            return devices.find_mic()

    def test_the_mic_is_the_input_the_mac_uses(self):
        self.assertEqual(self.choose(3), "3 1 48000 USB Microphone")

    def test_a_loopback_default_input_falls_back_to_another(self):
        self.assertEqual(self.choose(0), "1 1 48000 Virtual Meeting Input")


if __name__ == "__main__":
    unittest.main()
