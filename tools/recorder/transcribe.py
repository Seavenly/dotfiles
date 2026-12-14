#!/usr/bin/env python3
"""Transcribe meeting recordings with speaker diarization.

Both tracks are transcribed with Parakeet on the Apple GPU (MLX) and
diarized with pyannote on the GPU (MPS) when it is available. Each word takes
the speaker who held the floor while it was spoken, so a turn that changes
speaker mid-sentence is split at the change.

The microphone usually still carries a quiet copy of the call after echo
cancellation, and Parakeet is sensitive enough to transcribe it. Before
transcription, the microphone is silenced wherever someone remote is talking
and the microphone is no louder than that echo, so only voices in the room
reach the model.

The kind of meeting is worked out from the recording, not asked for: people
on the system track are on the call, and people on the microphone are in the
room. The user is told apart from others in the room by a voice print (see
voices.py), which learns itself from remote meetings, where the microphone
hears only the user. A microphone word that the call's transcript also has at
the same moment is echo the gate let through, and is dropped.
"""

import argparse
import bisect
import os
import re
import sys
import tempfile
import warnings
from dataclasses import dataclass
from pathlib import Path

import numpy as np

import voices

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

# Naming microphone speakers, by cosine similarity of speaker embeddings.
# Measured on remote meetings the print did not learn from: the user's 3 s
# of speech scores 0.63 or more 95% of the time (2 s: 0.50, a whole meeting:
# 0.96-0.99), and other people's 3 s at most 0.61 in 277 tries (a whole
# speaker: 0.53). A speaker this close to a print is that person.
PRINT_MATCH = 0.6
# A remote meeting teaches the print only from a speaker this close to it,
# with at least LEARN_MIN_SECONDS of speech. Before any print exists, the
# first one comes from a remote meeting whose microphone speaker holds at
# least LEARN_DOMINANCE of the microphone's speech.
LEARN_MATCH = 0.85
LEARN_MIN_SECONDS = 30.0
LEARN_DOMINANCE = 0.6
# A microphone word that the call's transcript also has, starting within
# this many seconds, next to another such word, is the call's echo. A microphone speaker with at least
# ECHO_SHARE of their words echoed is echo through and through. Measured on
# the same meetings: echo speakers 59-82%, the user under 25%. (The voice of
# an echo speaker is no guide: the user talking over the call scores up to
# 0.94 against the person talked over.)
ECHO_WORD_SECONDS = 0.6
ECHO_SHARE = 0.5
# In a remote meeting, a microphone speaker heard at least this share of the
# time while the call was talking is crosstalk: the user talking over the
# call, mixed with its echo so that it matches no print. Measured: crosstalk
# 29-60%, the user's own turns 3-15%, as anyone else's in the room would be.
CROSSTALK_SHARE = 0.25
# The system track holds a call when it carries at least this much speech.
CALL_MIN_SECONDS = 30.0
# An unmatched microphone speaker with less speech than this is a stray of
# the user's own voice, not someone else in the room.
STRAY_SECONDS = 10.0

ROOM, ECHO = "room", "echo"


@dataclass
class Word:
    text: str
    start: float
    end: float
    sentence: int
    speaker: str | None = None


@dataclass
class Cluster:
    """One diarized speaker: how long they spoke, and their voice embedding."""
    seconds: float
    embedding: np.ndarray | None
    # The share of the speech heard while the call was talking.
    during_call: float = 0.0
    # The share of the words that echo the call.
    echoed: float = 0.0


@dataclass
class Naming:
    """Who each microphone speaker is: a print's name, ROOM or ECHO.

    `learn` is the speaker whose voice should teach the user's print, and
    `learn_skipped` says why there is none.
    """
    names: dict
    learn: Cluster | None = None
    learn_skipped: str = ""


def get_hf_token():
    """Resolve HuggingFace token from env or cached login."""
    token = os.environ.get("HF_TOKEN", "")
    if token:
        return token

    token_file = Path.home() / ".cache" / "huggingface" / "token"
    if token_file.exists():
        return token_file.read_text().strip()

    return ""


def require_hf_token():
    token = get_hf_token()
    if not token:
        sys.exit("No HuggingFace token found. Run: rec auth  (or set HF_TOKEN)")
    return token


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


def number_speakers(words, fallback, keep=()):
    """Rename diarization labels to Speaker 1..N in order of first speech.

    Pass words in time order. Labels in `keep`, such as names from voice
    prints, stay as they are, and words without a speaker take `fallback`.
    """
    names = {}
    for word in words:
        if word.speaker is None:
            word.speaker = fallback
        elif word.speaker in keep:
            continue
        elif word.speaker in names:
            word.speaker = names[word.speaker]
        else:
            names[word.speaker] = f"Speaker {len(names) + 1}"
            word.speaker = names[word.speaker]
    return words


def measure_crosstalk(turns, clusters, system):
    """Set each cluster's share of speech heard while the call was talking."""
    active = frame_levels_db(system) > REMOTE_ACTIVE_DB
    heard = {label: [0, 0] for label in clusters}
    for start, end, label in turns:
        first = int(start / GATE_FRAME_SECONDS)
        last = min(int(end / GATE_FRAME_SECONDS), len(active))
        if label in heard and last > first:
            heard[label][0] += int(active[first:last].sum())
            heard[label][1] += last - first
    for label, (talking, total) in heard.items():
        clusters[label].during_call = talking / total if total else 0.0


def is_call(turns):
    """Whether the system track's diarized turns add up to a call.

    A notification or a short clip on the computer isn't one, and must not
    make an in-person meeting look remote: a remote meeting teaches the
    user's print from the microphone's main speaker.
    """
    return sum(end - start for start, end, _ in turns) >= CALL_MIN_SECONDS


def _spoken(text):
    return re.sub(r"[^\w']", "", text.lower())


def echoed_words(mic_words, call_words):
    """For each microphone word, whether it is the call's echo.

    A word heard on both tracks at the same moment came from the call, but a
    single common word ("yeah", "so") also matches by chance when the user
    talks over someone. So a match counts only next to another: on past
    meetings that dropped the user's own words by chance six times less
    often, and kept 97% of the echo removed.
    """
    starts = [word.start for word in call_words]
    matched = []
    for word in mic_words:
        first = bisect.bisect_left(starts, word.start - ECHO_WORD_SECONDS)
        last = bisect.bisect_right(starts, word.start + ECHO_WORD_SECONDS)
        text = _spoken(word.text)
        matched.append(bool(text) and any(
            _spoken(call_words[index].text) == text for index in range(first, last)
        ))
    return [
        is_match and ((index > 0 and matched[index - 1])
                      or (index + 1 < len(matched) and matched[index + 1]))
        for index, is_match in enumerate(matched)
    ]


def measure_echo(mic_words, echoed, clusters):
    """Set each cluster's share of words that echo the call."""
    counts = {label: [0, 0] for label in clusters}
    for word, is_echo in zip(mic_words, echoed):
        if word.speaker in counts:
            counts[word.speaker][0] += is_echo
            counts[word.speaker][1] += 1
    for label, (echoes, total) in counts.items():
        clusters[label].echoed = echoes / total if total else 0.0


def name_mic_speakers(mic, on_call, prints):
    """Tell who each microphone speaker is.

    `mic` maps diarization labels to Clusters; `on_call` says whether anyone
    spoke on the call. `prints` maps names to voice prints. A speaker whose
    words mostly echo the call is ECHO, one who matches a print takes its
    name, and the rest are others in the ROOM. In a remote meeting, crosstalk
    and short strays are the user, and so is the main speaker when no print
    matches.
    """
    names, matched = {}, set()
    heard = [label for label in mic if mic[label].echoed < ECHO_SHARE]
    largest = max(heard, key=lambda label: mic[label].seconds, default=None)

    for label, cluster in mic.items():
        scores = {
            name: voices.similarity(cluster.embedding, vector)
            for name, vector in prints.items()
        }
        scores = {name: score for name, score in scores.items() if score is not None}
        best = max(scores, key=scores.get, default=None)
        if cluster.echoed >= ECHO_SHARE:
            names[label] = ECHO
        elif best is not None and scores[best] >= PRINT_MATCH:
            names[label] = best
            matched.add(best)
        elif on_call and (cluster.during_call >= CROSSTALK_SHARE
                          or cluster.seconds < STRAY_SECONDS):
            names[label] = voices.ME
        else:
            names[label] = ROOM
    if on_call and largest is not None and voices.ME not in matched \
            and names[largest] == ROOM:
        # In a call, the echo-gated microphone is mostly the user.
        names[largest] = voices.ME

    naming = Naming(names)
    me_print = prints.get(voices.ME)
    total = sum(mic[label].seconds for label in heard)
    if not on_call:
        naming.learn_skipped = "nobody spoke on the call, so the microphone may hear others"
        return naming
    if largest is None or names[largest] != voices.ME:
        naming.learn_skipped = "the microphone's main speaker isn't Me"
        return naming
    cluster = mic[largest]
    if cluster.seconds < LEARN_MIN_SECONDS:
        naming.learn_skipped = f"Me spoke for only {cluster.seconds:.0f} s"
    elif me_print is None and cluster.seconds < LEARN_DOMINANCE * total:
        naming.learn_skipped = "with no print yet, the microphone heard more than one voice"
    elif me_print is not None and (voices.similarity(cluster.embedding, me_print) or 0) < LEARN_MATCH:
        naming.learn_skipped = "the microphone's main speaker isn't a close match for Me"
    else:
        naming.learn = cluster
    return naming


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


def load_pipeline(hf_token):
    """Load the diarization pipeline onto the GPU when there is one."""
    os.environ.setdefault("PYTORCH_ENABLE_MPS_FALLBACK", "1")
    import torch
    from pyannote.audio import Pipeline

    device = torch.device("mps" if torch.backends.mps.is_available() else "cpu")
    print(f"  diarizing on {device.type}")
    pipeline = Pipeline.from_pretrained(DIARIZATION_MODEL, token=hf_token)
    pipeline.to(device)
    return pipeline


def diarize(pipeline, audio, speakers):
    """Diarize 16 kHz mono audio.

    Returns non-overlapping (start, end, label) turns and a Cluster for each
    label, with its share of the turns and its voice embedding.
    """
    import torch

    output = pipeline(
        {"waveform": torch.from_numpy(audio[None, :]), "sample_rate": SAMPLE_RATE},
        **speakers,
    )
    # The exclusive view keeps one speaker at a time, which matches words.
    turns = [
        (segment.start, segment.end, label)
        for segment, _, label in output.exclusive_speaker_diarization.itertracks(
            yield_label=True
        )
    ]
    embeddings = output.speaker_embeddings
    clusters = {}
    for index, label in enumerate(output.speaker_diarization.labels()):
        embedding = embeddings[index] if embeddings is not None and index < len(embeddings) else None
        clusters[label] = Cluster(0.0, voices.unit(embedding) if embedding is not None else None)
    for start, end, label in turns:
        clusters.setdefault(label, Cluster(0.0, None)).seconds += end - start
    return turns, clusters


def format_timestamp(seconds):
    """Format seconds as HH:MM:SS or MM:SS."""
    m, s = divmod(int(seconds), 60)
    h, m = divmod(m, 60)
    if h > 0:
        return f"{h}:{m:02d}:{s:02d}"
    return f"{m:02d}:{s:02d}"


def _speaker_order(name):
    """Me first, then names, then Speaker 1, 2, … 10 in number order."""
    number = name.removeprefix("Speaker ")
    if number.isdigit():
        return (2, int(number), "")
    return (0 if name == voices.ME else 1, 0, name)


def describe_meeting(mic_names, call_names, on_call=None):
    """One line on the kind of meeting and who was where.

    `on_call` defaults to whether anyone spoke on the system track. Without a
    call, voices from the computer (a clip, a notification) are listed as
    such, and the meeting is in person.
    """
    if on_call is None:
        on_call = bool(call_names)
    in_room = sorted(mic_names, key=_speaker_order)
    on_computer = sorted(call_names, key=_speaker_order)
    others = [name for name in in_room if name != voices.ME]
    if on_call and others:
        kind = "Hybrid meeting"
    elif on_call:
        kind = "Remote meeting"
    else:
        kind = "In-person meeting"
    parts = [kind + "."]
    if in_room:
        parts.append(f"In the room: {', '.join(in_room)}.")
    if on_computer:
        where = "On the call" if on_call else "From the computer"
        parts.append(f"{where}: {', '.join(on_computer)}.")
    return " ".join(parts)


def write_markdown(segments, output_path, rec_dir, summary=None, notes=()):
    """Write merged transcript as markdown."""
    dirname = Path(rec_dir).name
    with open(output_path, "w") as f:
        f.write(f"# Meeting Transcript — {dirname}\n\n")
        if summary:
            f.write(f"{summary}\n\n")
        for note in notes:
            f.write(f"> {note}\n\n")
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

    # Read the prints first: a store that can't be read should cost nothing.
    store = voices.VoiceStore.load(DIARIZATION_MODEL)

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
    if sys_audio is not None and not sys_audio.any():
        # Nothing was played, or the system recorder never got going.
        sys_audio = None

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
        sys_words = transcribe_audio(model, sys_audio)
        print(f"  {len(sys_words)} words found")

    if not mic_words and not sys_words:
        print("No speech detected in either track.")
        sys.exit(0)

    notes = []
    pipeline = load_pipeline(hf_token) if hf_token else None
    on_call = bool(sys_words)
    if sys_words and pipeline is not None:
        print("Diarizing system audio (identifying speakers on the call)...")
        turns, _ = diarize(pipeline, sys_audio, speaker_hints(args))
        on_call = is_call(turns)
        if not on_call:
            print(f"  under {CALL_MIN_SECONDS:.0f} s of speech from the computer: not a call")
        assign_speakers(sys_words, turns)
        for word in sys_words:
            if word.speaker is not None:
                word.speaker = f"call:{word.speaker}"

    keep = {voices.ME, *store.voices}
    if mic_words and pipeline is not None:
        print("Diarizing mic track (identifying speakers in the room)...")
        turns, mic = diarize(pipeline, mic_audio, {})
        assign_speakers(mic_words, turns)
        if sys_audio is not None:
            measure_crosstalk(turns, mic, sys_audio)
        echoed = echoed_words(mic_words, sys_words)
        measure_echo(mic_words, echoed, mic)
        naming = name_mic_speakers(mic, on_call, store.prints())
        main_label = max(
            (label for label, name in naming.names.items() if name != ECHO),
            key=lambda label: mic[label].seconds,
            default=None,
        )
        kept = []
        for word, is_echo in zip(mic_words, echoed):
            label = word.speaker if word.speaker in naming.names else main_label
            name = naming.names.get(label, voices.ME)
            if is_echo or name == ECHO:
                continue
            word.speaker = f"room:{label}" if name == ROOM else name
            kept.append(word)
        dropped = len(mic_words) - len(kept)
        if dropped:
            print(f"  dropped {dropped} mic words that were echo of the call")
        mic_words = kept
        if naming.learn is not None:
            store.learn(voices.ME, Path(rec_dir).name, naming.learn.embedding, naming.learn.seconds)
            store.save()
            print(f"  learned {naming.learn.seconds / 60:.1f} min of your voice into {store.path}")
        if voices.ME not in store.voices and voices.ME not in naming.names.values():
            notes.append("Nobody is labelled Me: the recorder has no print of your voice yet. "
                         "It learns one from any remote meeting, or run `rec voice learn`.")
    else:
        mic_words = [word for word, is_echo in zip(mic_words, echoed_words(mic_words, sys_words))
                     if not is_echo]
        for word in mic_words:
            word.speaker = voices.ME

    number_speakers(sorted(mic_words + sys_words, key=lambda word: word.start),
                    fallback="Remote", keep=keep)
    summary = describe_meeting({word.speaker for word in mic_words},
                               {word.speaker for word in sys_words}, on_call)

    print("Merging transcripts...")
    merged = merge_segments(segments_from_words(mic_words), segments_from_words(sys_words))

    write_markdown(merged, output_path, rec_dir, summary, notes)
    print(f"\nTranscript saved: {output_path}")
    print(f"  {summary}")
    print(f"  {len(merged)} segments, {len(set(s['speaker'] for s in merged))} speakers")


if __name__ == "__main__":
    main()
