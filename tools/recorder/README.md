# Recorder

The recorder is an optional, macOS-only stack. Install it with:

```sh
./dotfiles install --recorder
```

This installs `ffmpeg`, BlackHole 2ch, and a locked uv environment outside the
repository at `~/.local/share/dotfiles/recorder-venv`.

Manual setup is still required:

1. In Audio MIDI Setup, create a Multi-Output Device containing both your
   normal speakers/headphones and BlackHole 2ch.
2. Select that Multi-Output Device for system output when recording.
3. Accept the Hugging Face license for
   `pyannote/speaker-diarization-community-1`.
4. Run `rec auth`. This delegates to the Hugging Face CLI inside the recorder's
   isolated environment; no project dependency is exposed as a global command.

`rec` toggles basic recording. `rec auth` authenticates with Hugging Face.
`rec full` toggles recording and then cleans and transcribes it. Transcripts go
to `$NOTES_DIR/raw/meetings`; the default
`NOTES_DIR` is `~/notes` and is persisted in
`~/.config/dotfiles/paths.env`.

macOS counts a recording as the app's that started `rec` (a terminal, Collie),
and gives an app without microphone access silence rather than an error. So a
recording waits up to five seconds (`REC_MIC_GRACE_SECONDS`) for any sound from
the mic, which always picks up some noise when it has access. If only exact
zeros arrive, `rec` stops, removes the empty recording, posts a macOS
notification and exits with an error that names the fix: allow the app in
System Settings > Privacy & Security > Microphone.

## Transcription

`rec transcribe [path]` (and the end of `rec full`) runs on the Apple GPU:

- Both tracks are transcribed with Parakeet TDT 0.6B v2 through MLX. Set
  `REC_ASR_MODEL=mlx-community/parakeet-tdt-0.6b-v3` for meetings that are not
  in English. The first run downloads the model (about 2.3 GB) into the
  Hugging Face cache.
- Before the mic track is transcribed, it is silenced wherever someone on the
  call is talking and the mic carries nothing louder than their echo. Your own
  voice, including when you talk over someone, is kept.
- The system track is diarized with pyannote on MPS (CPU when MPS is
  unavailable). Remote turns are labelled `Speaker 1`, `Speaker 2`, … in order
  of first speech, and a sentence is split where the speaker changes.

pyannote works out the number of remote speakers itself. When you know it, pass
`--speakers N`, or a range with `--min-speakers N` and `--max-speakers N`, for
example `rec transcribe --speakers 3`.
