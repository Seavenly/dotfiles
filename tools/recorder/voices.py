#!/usr/bin/env python3
"""Voice prints: who a diarized speaker is, told by their voice.

A print is the average speaker embedding of one person's speech. Each
recording that taught a print keeps its own sample, so transcribing a
recording again replaces its sample instead of counting it twice, and a
sample from a recording that went wrong can be forgotten.

Prints are personal data. They live outside the repository, in
$REC_VOICES or $XDG_DATA_HOME/dotfiles/recorder/voices.json, readable only
by the user. The store holds any number of named prints; transcription
labels a speaker who matches one with its name. `Me`, the user, learns
itself from remote meetings, where the echo-gated microphone hears only
the user.

    voices.py [status]                 show the prints and what taught them
    voices.py learn [RECORDING...]     learn Me from recordings, by default
                                       the most recent remote meetings
    voices.py forget NAME [RECORDING]  drop a print, or one of its samples
"""

import argparse
import json
import os
import sys
import tempfile
from pathlib import Path

import numpy as np

ME = "Me"
FORMAT_VERSION = 1
# A print keeps the samples of the most recent recordings that taught it.
MAX_SAMPLES = 40
# One long meeting counts no more than this much speech toward a print.
SAMPLE_WEIGHT_CAP_SECONDS = 600.0
LEARN_DEFAULT_RECORDINGS = 10


def store_path():
    configured = os.environ.get("REC_VOICES")
    if configured:
        return Path(configured)
    data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share")
    return data / "dotfiles" / "recorder" / "voices.json"


def unit(vector):
    """The vector scaled to length 1, or None for a zero or invalid vector."""
    vector = np.asarray(vector, dtype=np.float64)
    norm = np.linalg.norm(vector)
    if not np.isfinite(norm) or norm == 0:
        return None
    return vector / norm


def similarity(a, b):
    """Cosine similarity of two embeddings, or None when either is empty."""
    a, b = unit(a), unit(b)
    if a is None or b is None or a.shape != b.shape:
        return None
    return float(a @ b)


def _well_formed(data):
    """Whether parsed JSON has the shape of a voice store."""
    if not isinstance(data, dict) or not isinstance(data.get("voices", {}), dict):
        return False
    for voice in data.get("voices", {}).values():
        samples = voice.get("samples") if isinstance(voice, dict) else None
        if not isinstance(samples, dict) or not all(
            isinstance(sample, dict) and isinstance(sample.get("embedding"), list)
            and isinstance(sample.get("seconds"), (int, float))
            for sample in samples.values()
        ):
            return False
    return True


class VoiceStore:
    """Named voice prints, each built from per-recording samples."""

    def __init__(self, path, model, voices=None):
        self.path = Path(path)
        self.model = model
        self.voices = voices if voices is not None else {}

    @classmethod
    def load(cls, model, path=None):
        """The store at `path`, empty when it is missing or for another model.

        Embeddings from one diarization model mean nothing to another, so a
        store made with a different model starts over rather than mislabel.
        """
        path = Path(path) if path is not None else store_path()
        try:
            data = json.loads(path.read_text())
            if not _well_formed(data):
                raise ValueError("not a voice store")
        except FileNotFoundError:
            return cls(path, model)
        except ValueError as error:
            # A store that can't be read must not stop a transcription. Keep
            # it for a look, and start over.
            aside = path.with_name(path.name + ".corrupt")
            os.replace(path, aside)
            print(f"Warning: couldn't read the voice prints in {path} ({error}); "
                  f"moved them to {aside} and started over.")
            return cls(path, model)
        if data.get("version") != FORMAT_VERSION or data.get("model") != model:
            print(f"Note: the voice prints in {path} were made for another model; "
                  "they are ignored and will be replaced.")
            return cls(path, model)
        return cls(path, model, data["voices"] if "voices" in data else {})

    def save(self):
        """Write the store atomically, readable only by the user."""
        self.path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        payload = json.dumps(
            {"version": FORMAT_VERSION, "model": self.model, "voices": self.voices},
            indent=1,
        )
        handle, temporary = tempfile.mkstemp(dir=self.path.parent, prefix=".voices-")
        try:
            with os.fdopen(handle, "w") as file:
                file.write(payload + "\n")
            os.chmod(temporary, 0o600)
            os.replace(temporary, self.path)
        except BaseException:
            os.unlink(temporary)
            raise

    def learn(self, name, source, embedding, seconds):
        """Keep `embedding` as `source`'s sample of `name`, replacing any earlier one."""
        vector = unit(embedding)
        if vector is None:
            return False
        samples = self.voices.setdefault(name, {"samples": {}})["samples"]
        samples.pop(source, None)
        samples[source] = {"seconds": round(float(seconds), 1),
                           "embedding": [round(value, 6) for value in vector.tolist()]}
        # Recording names are timestamps, so the oldest sort first.
        for stale in sorted(samples)[:-MAX_SAMPLES]:
            del samples[stale]
        return True

    def forget(self, name, source=None):
        """Drop a print, or one recording's sample of it. True if anything went."""
        if name not in self.voices:
            return False
        if source is None:
            del self.voices[name]
            return True
        samples = self.voices[name]["samples"]
        if samples.pop(source, None) is None:
            return False
        if not samples:
            del self.voices[name]
        return True

    def prints(self):
        """Each name's print: its samples' mean, weighted by speech, as a unit vector."""
        prints = {}
        for name, voice in self.voices.items():
            samples = voice["samples"].values()
            if not samples:
                continue
            total = sum(
                min(sample["seconds"], SAMPLE_WEIGHT_CAP_SECONDS) * np.asarray(sample["embedding"])
                for sample in samples
            )
            vector = unit(total)
            if vector is not None:
                prints[name] = vector
        return prints


def recordings_root():
    notes = Path(os.environ.get("NOTES_DIR", Path.home() / "notes"))
    return notes / "raw" / "meetings"


def status(store):
    print(f"Voice prints: {store.path}")
    if not store.voices:
        print("  none yet. Transcribing a remote meeting teaches Me, or run: rec voice learn")
        return
    for name, voice in sorted(store.voices.items()):
        samples = voice["samples"]
        minutes = sum(sample["seconds"] for sample in samples.values()) / 60
        print(f"  {name}: {len(samples)} recordings, {minutes:.0f} min of speech, "
              f"newest {max(samples)}")


def has_sound(path):
    """Whether a WAV file holds anything but digital silence."""
    import soundfile as sf

    return any(block.any() for block in sf.blocks(str(path), blocksize=1 << 20))


def default_recordings(root, count):
    """The most recent recordings whose system track holds sound."""
    found = []
    for folder in sorted(root.iterdir(), reverse=True) if root.is_dir() else []:
        system = folder / "system.wav"
        if folder.is_dir() and system.exists() and has_sound(system):
            found.append(folder)
            if len(found) == count:
                break
    return list(reversed(found))


def learn(store, recordings):
    """Learn Me from each recording, oldest first, with transcription's own rules."""
    import transcribe

    pipeline = transcribe.load_pipeline(transcribe.require_hf_token())
    for folder in recordings:
        folder = Path(folder)
        mic_path = folder / "mic_cleaned.wav"
        if not mic_path.exists():
            mic_path = folder / "mic.wav"
        if not mic_path.exists() or not (folder / "system.wav").exists():
            print(f"{folder.name}: skipped, it needs both a mic and a system track")
            continue
        system = transcribe.load_track(folder / "system.wav")
        mic, _ = transcribe.gate_echo(transcribe.load_track(mic_path), system)
        mic_turns, mic_clusters = transcribe.diarize(pipeline, mic, {})
        transcribe.measure_crosstalk(mic_turns, mic_clusters, system)
        call_turns, _ = transcribe.diarize(pipeline, system, {})
        naming = transcribe.name_mic_speakers(
            mic_clusters, transcribe.is_call(call_turns), store.prints()
        )
        if naming.learn is None:
            print(f"{folder.name}: skipped, {naming.learn_skipped}")
            continue
        store.learn(ME, folder.name, naming.learn.embedding, naming.learn.seconds)
        store.save()
        print(f"{folder.name}: learned {naming.learn.seconds / 60:.1f} min of Me")


def main(argv=None):
    parser = argparse.ArgumentParser(description="Manage the recorder's voice prints.")
    commands = parser.add_subparsers(dest="command")
    commands.add_parser("status", help="show the prints and what taught them")
    learning = commands.add_parser("learn", help="learn Me from remote meeting recordings")
    learning.add_argument("recordings", nargs="*", help="recording directories")
    learning.add_argument("--count", type=int, default=LEARN_DEFAULT_RECORDINGS,
                          help="how many recent recordings to learn from by default")
    forgetting = commands.add_parser("forget", help="drop a print, or one of its samples")
    forgetting.add_argument("name")
    forgetting.add_argument("recording", nargs="?", help="recording directory or name")
    args = parser.parse_args(sys.argv[1:] if argv is None else argv)

    # Run as a script, this module is __main__; transcribe imports it as voices.
    # Register it under that name, so there is one VoiceStore, not two.
    sys.modules.setdefault("voices", sys.modules[__name__])
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from transcribe import DIARIZATION_MODEL

    store = VoiceStore.load(DIARIZATION_MODEL)
    if args.command == "learn":
        recordings = args.recordings or default_recordings(recordings_root(), args.count)
        if not recordings:
            sys.exit(f"No recordings with system audio in {recordings_root()}")
        learn(store, recordings)
        status(store)
    elif args.command == "forget":
        source = Path(args.recording).name if args.recording else None
        if not store.forget(args.name, source):
            sys.exit(f"No {'sample ' + source + ' of ' if source else 'print '}{args.name}")
        store.save()
        status(store)
    else:
        status(store)


if __name__ == "__main__":
    main()
