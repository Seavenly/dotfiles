#!/usr/bin/env python3
"""Record audio from a selected device to WAV using sounddevice + soundfile.

The audio callback only hands blocks over; the main thread writes them, so a
slow disk can't make the device drop audio, and it notices when the device
stops sending any (a Bluetooth mic that went away). A recording that ends on
its own like that, or on a write error, says why on stderr, exits non-zero
and posts a notification through rec, since nobody may be watching.
"""

import argparse
import os
import queue
import signal
import subprocess
import sys
import tempfile
import time

import sounddevice as sd
import soundfile as sf

# No audio for this long means the device has stopped.
STALL_SECONDS = 5.0
POLL_SECONDS = 0.25


def parse_args(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("output", help="Output WAV file path")
    parser.add_argument("--device", type=int, required=True, help="Audio device index")
    parser.add_argument("--channels", type=int, default=1)
    parser.add_argument("--samplerate", type=int, default=48000)
    parser.add_argument(
        "--heard",
        help="File to create once any sample isn't exactly zero. A microphone always picks "
        "up some noise, so a stream of exact zeros means macOS is withholding it.",
    )
    parser.add_argument(
        "--started",
        help="File to write, once the first block arrives, with the Unix time of the "
        "recording's first sample. The call recorder starts its track at that moment.",
    )
    parser.add_argument("--label", default="recorder", help="What to call this track in a notification")
    return parser.parse_args(argv)


def alert(title, body):
    """Notify through rec, which knows how; never fail the recorder over it."""
    rec = os.path.join(os.path.dirname(os.path.abspath(__file__)), "rec")
    try:
        subprocess.run([rec, "__alert", title, body], timeout=15,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.SubprocessError):
        pass


def first_sample_time(time_info, now):
    """The Unix time of a callback's first sample: now, less how long ago the device took it."""
    latency = time_info.currentTime - time_info.inputBufferAdcTime
    return now - latency if time_info.inputBufferAdcTime > 0 and 0 <= latency < 1 else now


def write_started(path, stamp):
    """Writes the start time whole, so a reader never sees half of it."""
    folder = os.path.dirname(os.path.abspath(path))
    with tempfile.NamedTemporaryFile("w", dir=folder, delete=False) as file:
        file.write(f"{stamp:.6f}\n")
    os.replace(file.name, path)


def record(file, args, blocks, stopping, clock=time.monotonic):
    """Write blocks until asked to stop. Returns the reason recording ended early, or None.

    The watch for a stalled device starts with the first block: until then the
    stream may be waiting on macOS's microphone prompt, which rec looks after.
    """
    heard = args.heard is None
    problems = {}
    last = None
    try:
        while not stopping():
            try:
                data, status, started = blocks.get(timeout=POLL_SECONDS)
            except queue.Empty:
                if last is not None and clock() - last > STALL_SECONDS:
                    return f"the device stopped sending audio for {STALL_SECONDS:.0f} s"
                continue
            if last is None and args.started:
                write_started(args.started, started)
            last = clock()
            if status:
                text = str(status)
                if text not in problems:
                    print(f"audio problem: {text}", file=sys.stderr, flush=True)
                problems[text] = problems.get(text, 0) + 1
            file.write(data)
            if not heard and data.any():
                heard = True
                open(args.heard, "w").close()
        # Write what had arrived before the stop.
        while True:
            try:
                file.write(blocks.get_nowait()[0])
            except queue.Empty:
                break
    except (OSError, sf.LibsndfileError) as error:
        return f"couldn't write the recording ({error})"
    finally:
        for text, count in problems.items():
            if count > 1:
                print(f"audio problem: {text} ({count} times)", file=sys.stderr, flush=True)
    return None


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    blocks = queue.Queue()
    stop = []

    def callback(indata, frames, time_info, status):
        blocks.put((indata.copy(), status, first_sample_time(time_info, time.time())))

    def on_signal(sig, frame):
        stop.append(sig)

    signal.signal(signal.SIGINT, on_signal)
    signal.signal(signal.SIGTERM, on_signal)

    # A device or file that can't be opened is a failure to start, which rec
    # reports itself from this log.
    try:
        file = sf.SoundFile(args.output, mode="w", samplerate=args.samplerate,
                            channels=args.channels, subtype="PCM_16")
        stream = sd.InputStream(device=args.device, channels=args.channels,
                                samplerate=args.samplerate, callback=callback)
    except (OSError, sd.PortAudioError, sf.LibsndfileError) as error:
        print(error, file=sys.stderr, flush=True)
        return 1
    with file:
        try:
            with stream:
                reason = record(file, args, blocks, lambda: bool(stop))
        except sd.PortAudioError as error:
            reason = str(error)
    if reason is None:
        return 0
    print(f"Recording stopped early: {reason}", file=sys.stderr, flush=True)
    alert("Recording stopped early",
          f"The {args.label} stopped: {reason}. What was recorded until then is kept.")
    return 3


if __name__ == "__main__":
    sys.exit(main())
