#!/usr/bin/env python3
"""Transcribe meeting recordings with speaker diarization.

Both tracks are transcribed with Parakeet on the Apple GPU (MLX). The system
track is diarized with pyannote on the GPU (MPS) when it is available, and
each word takes the speaker who held the floor while it was spoken, so a
turn that changes speaker mid-sentence is split at the change.

The microphone usually still carries a quiet copy of the call after echo
cancellation, and Parakeet is sensitive enough to transcribe it. Before
transcription, the microphone is silenced wherever someone remote is talking
and the microphone is no louder than that echo, so only the user's own voice
reaches the model.
"""

import argparse
import bisect
import os
import sys
import tempfile
import warnings
from dataclasses import dataclass
from pathlib import Path

import numpy as np

ASR_MODEL = os.environ.get("REC_ASR_MODEL", "mlx-community/parakeet-tdt-0.6b-v2")
DIARIZATION_MODEL = "pyannote/speaker-diarization-community-1"
SAMPLE_RATE = 16_000
CHUNK_SECONDS = 120.0
CHUNK_OVERLAP_SECONDS = 15.0

# Echo gate. Levels are measured on short frames. The system track counts as
# remote speech above REMOTE_ACTIVE_DB. While it is, microphone frames more
# than ECHO_BELOW_VOICE_DB under the user's voice are silenced. The user's
# voice level is the loud end (VOICE_PERCENTILE) of the microphone while the
# call is silent, and the resulting threshold stays inside ECHO_THRESHOLD_DB.
GATE_FRAME_SECONDS = 0.05
REMOTE_ACTIVE_DB = -60.0
REMOTE_HOLD_SECONDS = 0.5
OWN_VOICE_HOLD_SECONDS = 0.3
DIGITAL_SILENCE_DB = -100.0
VOICE_PERCENTILE = 90
VOICE_MIN_SECONDS = 10.0
ECHO_BELOW_VOICE_DB = 20.0
ECHO_THRESHOLD_DB = (-50.0, -38.0)
ECHO_FALLBACK_DB = -45.0

# Consecutive segments from one speaker join when the gap is shorter.
MERGE_GAP_SECONDS = 2.0


@dataclass
class Word:
    text: str
    start: float
    end: float
    sentence: int
    speaker: str | None = None


def get_hf_token():
    """Resolve HuggingFace token from env or cached login."""
    token = os.environ.get("HF_TOKEN", "")
    if token:
        return token

    token_file = Path.home() / ".cache" / "huggingface" / "token"
    if token_file.exists():
        return token_file.read_text().strip()

    return ""


def load_track(path):
    """Read a WAV file as 16 kHz mono float32."""
    import soundfile as sf
    from scipy.signal import resample_poly

    audio, rate = sf.read(path, dtype="float32", always_2d=True)
    audio = audio.mean(axis=1)
    if rate != SAMPLE_RATE:
        divisor = np.gcd(rate, SAMPLE_RATE)
        audio = resample_poly(audio, SAMPLE_RATE // divisor, rate // divisor)
    return audio.astype(np.float32)


def words_from_sentences(sentences):
    """Join Parakeet's subword tokens into words, keeping sentence indexes.

    A token that starts with a space begins a new word.
    """
    words = []
    for index, sentence in enumerate(sentences):
        current = None
        for token in sentence.tokens:
            if current is None or token.text.startswith(" "):
                if current is not None and current.text:
                    words.append(current)
                current = Word(token.text.strip(), token.start, token.end, index)
            else:
                current.text += token.text
                current.end = token.end
        if current is not None and current.text:
            words.append(current)
    return words


def transcribe_track(model, path):
    """Transcribe one audio file into timed words."""
    result = model.transcribe(
        path,
        chunk_duration=CHUNK_SECONDS,
        overlap_duration=CHUNK_OVERLAP_SECONDS,
    )
    return words_from_sentences(result.sentences)


def transcribe_audio(model, audio):
    """Transcribe 16 kHz mono audio held in memory into timed words."""
    import soundfile as sf

    with tempfile.TemporaryDirectory(prefix="rec-") as scratch:
        path = os.path.join(scratch, "track.wav")
        sf.write(path, audio, SAMPLE_RATE, subtype="FLOAT")
        return transcribe_track(model, path)


def frame_levels_db(audio):
    """RMS level of each gate frame, in dBFS."""
    size = int(GATE_FRAME_SECONDS * SAMPLE_RATE)
    count = len(audio) // size
    frames = audio[: count * size].reshape(count, size).astype(np.float64)
    return 20 * np.log10(np.sqrt(np.mean(np.square(frames), axis=1)) + 1e-12)


def echo_threshold(mic_db, remote):
    """Microphone level below which frames during remote speech are echo.

    The user's voice level is read from the microphone while the call is
    silent, where its loud frames are the user talking.
    """
    quiet = mic_db[~remote & (mic_db > DIGITAL_SILENCE_DB)]
    if quiet.size * GATE_FRAME_SECONDS < VOICE_MIN_SECONDS:
        return ECHO_FALLBACK_DB
    voice = np.percentile(quiet, VOICE_PERCENTILE)
    return float(np.clip(voice - ECHO_BELOW_VOICE_DB, *ECHO_THRESHOLD_DB))


def dilate(mask, frames):
    """Widen every True run in a frame mask by `frames` on both sides."""
    if frames <= 0 or not mask.any():
        return mask
    kernel = np.ones(2 * frames + 1)
    return np.convolve(mask.astype(float), kernel, mode="same") > 0


def gate_echo(mic, system):
    """Silence the microphone where it only carries the call's echo.

    Returns the gated microphone audio and how many seconds were silenced.
    """
    count = min(len(mic), len(system)) // int(GATE_FRAME_SECONDS * SAMPLE_RATE)
    if count == 0:
        return mic, 0.0
    mic_db = frame_levels_db(mic)[:count]
    system_db = frame_levels_db(system)[:count]

    remote = dilate(
        system_db > REMOTE_ACTIVE_DB,
        round(REMOTE_HOLD_SECONDS / GATE_FRAME_SECONDS),
    )
    threshold = echo_threshold(mic_db, remote)
    own_voice = dilate(
        mic_db > threshold, round(OWN_VOICE_HOLD_SECONDS / GATE_FRAME_SECONDS)
    )
    silenced = remote & ~own_voice
    if not silenced.any():
        return mic, 0.0

    size = int(GATE_FRAME_SECONDS * SAMPLE_RATE)
    keep = ~silenced
    gain = np.ones(len(mic), dtype=np.float32)
    gain[: count * size] = np.repeat(keep, size)
    # A 10 ms ramp across each edge keeps the gate from clicking.
    half = int(0.005 * SAMPLE_RATE)
    for frame in np.flatnonzero(keep[1:] != keep[:-1]) + 1:
        edge = frame * size
        gain[edge - half:edge + half] = np.linspace(
            keep[frame - 1], keep[frame], 2 * half, dtype=np.float32
        )
    return mic * gain, float(silenced.sum() * GATE_FRAME_SECONDS)


def assign_speakers(words, turns):
    """Give each word the diarized speaker it overlaps most.

    `turns` holds non-overlapping (start, end, speaker) tuples sorted by
    start. A word inside no turn takes the nearest turn within a second, so
    clipped word edges don't lose their speaker.
    """
    starts = [turn[0] for turn in turns]
    for word in words:
        first = max(bisect.bisect_right(starts, word.start) - 1, 0)
        last = bisect.bisect_right(starts, word.end)
        best, best_overlap = None, 0.0
        for start, end, speaker in turns[first:last]:
            overlap = min(end, word.end) - max(start, word.start)
            if overlap > best_overlap:
                best, best_overlap = speaker, overlap
        if best is None:
            best_distance = 1.0
            for start, end, speaker in turns[max(first - 1, 0):last + 1]:
                distance = max(start - word.end, word.start - end, 0.0)
                if distance <= best_distance:
                    best, best_distance = speaker, distance
        word.speaker = best
    return words


def number_speakers(words, fallback):
    """Rename diarization labels to Speaker 1..N in order of first speech."""
    names = {}
    for word in words:
        if word.speaker is None:
            word.speaker = fallback
        elif word.speaker in names:
            word.speaker = names[word.speaker]
        else:
            names[word.speaker] = f"Speaker {len(names) + 1}"
            word.speaker = names[word.speaker]
    return words


def segments_from_words(words, speaker=None):
    """Group words into segments that end at a sentence or speaker change."""
    segments = []
    for word in words:
        label = speaker or word.speaker
        if (
            segments
            and segments[-1]["speaker"] == label
            and segments[-1]["sentence"] == word.sentence
        ):
            segments[-1]["text"] += " " + word.text
            segments[-1]["end"] = word.end
        else:
            segments.append({
                "start": word.start,
                "end": word.end,
                "speaker": label,
                "sentence": word.sentence,
                "text": word.text,
            })
    for segment in segments:
        del segment["sentence"]
    return segments


def merge_segments(*tracks):
    """Merge segment lists chronologically, joining one speaker's runs."""
    combined = sorted(
        (segment for track in tracks for segment in track),
        key=lambda segment: segment["start"],
    )

    merged = []
    for segment in combined:
        if (
            merged
            and merged[-1]["speaker"] == segment["speaker"]
            and segment["start"] - merged[-1]["end"] < MERGE_GAP_SECONDS
        ):
            merged[-1]["text"] += " " + segment["text"]
            merged[-1]["end"] = segment["end"]
        else:
            merged.append(dict(segment))

    return merged


def diarize(audio, hf_token, speakers):
    """Diarize 16 kHz mono audio into non-overlapping speaker turns."""
    os.environ.setdefault("PYTORCH_ENABLE_MPS_FALLBACK", "1")
    import torch
    from pyannote.audio import Pipeline

    device = torch.device("mps" if torch.backends.mps.is_available() else "cpu")
    print(f"  diarizing on {device.type}")
    pipeline = Pipeline.from_pretrained(DIARIZATION_MODEL, token=hf_token)
    pipeline.to(device)
    output = pipeline(
        {"waveform": torch.from_numpy(audio[None, :]), "sample_rate": SAMPLE_RATE},
        **speakers,
    )
    # The exclusive view keeps one speaker at a time, which matches words.
    return [
        (segment.start, segment.end, label)
        for segment, _, label in output.exclusive_speaker_diarization.itertracks(
            yield_label=True
        )
    ]


def format_timestamp(seconds):
    """Format seconds as HH:MM:SS or MM:SS."""
    m, s = divmod(int(seconds), 60)
    h, m = divmod(m, 60)
    if h > 0:
        return f"{h}:{m:02d}:{s:02d}"
    return f"{m:02d}:{s:02d}"


def write_markdown(segments, output_path, rec_dir):
    """Write merged transcript as markdown."""
    dirname = Path(rec_dir).name
    with open(output_path, "w") as f:
        f.write(f"# Meeting Transcript — {dirname}\n\n")
        current_speaker = None
        for seg in segments:
            if seg["speaker"] != current_speaker:
                current_speaker = seg["speaker"]
                f.write(
                    f"\n**{current_speaker}** [{format_timestamp(seg['start'])}]\n\n"
                )
            f.write(f"{seg['text']}\n")
    return output_path


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="Transcribe a meeting recording with speaker diarization."
    )
    parser.add_argument("rec_dir", help="recording directory")
    parser.add_argument(
        "--speakers", type=int, help="exact number of remote speakers, if known"
    )
    parser.add_argument("--min-speakers", type=int, help="fewest remote speakers")
    parser.add_argument("--max-speakers", type=int, help="most remote speakers")
    args = parser.parse_args(argv)
    if args.speakers is not None and (args.min_speakers or args.max_speakers):
        parser.error("--speakers cannot be combined with --min/--max-speakers")
    return args


def speaker_hints(args):
    hints = {
        "num_speakers": args.speakers,
        "min_speakers": args.min_speakers,
        "max_speakers": args.max_speakers,
    }
    return {name: value for name, value in hints.items() if value is not None}


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    warnings.filterwarnings("ignore", module=r"(pyannote|torch|lightning)")

    rec_dir = args.rec_dir
    cleaned_path = os.path.join(rec_dir, "mic_cleaned.wav")
    mic_path = cleaned_path if os.path.exists(cleaned_path) else os.path.join(rec_dir, "mic.wav")
    sys_path = os.path.join(rec_dir, "system.wav")

    notes_root = Path(os.environ.get("NOTES_DIR", Path.home() / "notes"))
    notes_dir = notes_root / "raw" / "meetings"
    notes_dir.mkdir(parents=True, exist_ok=True)
    output_path = str(notes_dir / f"{Path(rec_dir).name}.md")

    if mic_path == cleaned_path:
        print(f"Using cleaned mic track: {cleaned_path}")

    hf_token = get_hf_token()
    if not hf_token:
        print("Warning: No HuggingFace token found. Speaker diarization will be skipped.")
        print("Run: rec auth  (or set HF_TOKEN env var)")
        print()

    # Lazy import so startup errors are clear
    from parakeet_mlx import from_pretrained

    print(f"Loading {ASR_MODEL} on the GPU...")
    model = from_pretrained(ASR_MODEL)

    mic_words, sys_words = [], []
    sys_audio = load_track(sys_path) if os.path.exists(sys_path) else None

    if os.path.exists(mic_path):
        mic_audio = load_track(mic_path)
        if sys_audio is not None:
            mic_audio, silenced = gate_echo(mic_audio, sys_audio)
            if silenced:
                print(f"Silenced {silenced / 60:.1f} min of call echo on the mic track")
        print("Transcribing mic track...")
        mic_words = transcribe_audio(model, mic_audio)
        print(f"  {len(mic_words)} words found")

    if sys_audio is not None:
        print("Transcribing system audio track...")
        sys_words = transcribe_track(model, sys_path)
        print(f"  {len(sys_words)} words found")

    if sys_words and hf_token:
        print("Diarizing system audio (identifying speakers)...")
        turns = diarize(sys_audio, hf_token, speaker_hints(args))
        assign_speakers(sys_words, turns)
    number_speakers(sys_words, fallback="Remote")

    if not mic_words and not sys_words:
        print("No speech detected in either track.")
        sys.exit(0)

    print("Merging transcripts...")
    merged = merge_segments(
        segments_from_words(mic_words, speaker="Me"),
        segments_from_words(sys_words),
    )

    write_markdown(merged, output_path, rec_dir)
    print(f"\nTranscript saved: {output_path}")
    print(f"  {len(merged)} segments, {len(set(s['speaker'] for s in merged))} speakers")


if __name__ == "__main__":
    main()
