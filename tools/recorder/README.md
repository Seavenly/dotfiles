# Recorder

The recorder is an optional, macOS-only stack. Install it with:

```sh
./dotfiles install --recorder
```

This installs `ffmpeg` and a locked uv environment outside the repository at
`~/.local/share/dotfiles/recorder-venv`, and builds `calltap`, the call
recorder, into `~/.local/share/dotfiles/recorder/calltap` from `calltap.m` (it
needs macOS 14.2 or later and the Command Line Tools; `rec` rebuilds it when
the source changes).

Manual setup is still required:

1. Accept the Hugging Face license for
   `pyannote/speaker-diarization-community-1`.
2. Run `rec auth`. This delegates to the Hugging Face CLI inside the recorder's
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
System Settings > Privacy & Security > Microphone. A recorder that fails to
start (a busy device, an audio error) is reported the same way, with the error
from its log (`mic.log` or `system.log` in the recording folder, kept when it
has something to say).

The mic is the input the Mac is set to use (System Settings > Sound > Input),
since meeting apps and webcams add inputs of their own. `rec` names it when
the recording starts.

The call is what call apps play: Zoom, the common browsers, Slack, Teams,
FaceTime and Webex. `calltap` takes their sound through a Core Audio process
tap, before it reaches any output, so the output you choose, its volume and
mute don't matter, and you can change them during a meeting. Other apps'
sound (music, notifications from apps not on the list) is left out. An app
that opens or quits during the meeting joins or leaves the recording.
`REC_CALL_APPS` replaces the list with comma-separated bundle IDs; each also
covers its helpers, so `com.google.Chrome` takes in `com.google.Chrome.helper`.

The call track starts at the mic's first sample and is silent wherever no
call app played, so the two tracks stay lined up for cleaning and
transcription.

Recording the call needs macOS's System Audio Recording permission, which,
like the microphone's, belongs to the app that started `rec`. The first
recording from an app asks for it. When it's refused, `rec` records only the
mic and says so with a notification; allow the app in System Settings >
Privacy & Security > Screen & System Audio Recording.

Each recorder writes its audio away from the audio device's thread, and a
recorder whose device stops sending audio (a Bluetooth mic that went away) or
whose disk fills up ends with a notification. What it recorded until then is
kept, and stopping the recording repeats the warning.

Every failure to start posts a notification, since a hotkey or the menu bar
shows no output, and so does the end of `rec full`'s background clean and
transcription: `Transcript ready` with the kind of meeting, or `Transcription
failed` with the path to `post.log`. A failed clean doesn't stop the
transcript; it is made from the uncleaned mic. `REC_NOTIFY=0` turns the
notifications off.

`rec clean` and `rec transcribe` without a path take the latest recording by
name, and refuse one that is still recording. `rec` takes a lock while it
starts or stops, so a second press in that moment
is refused rather than starting a second recording. Stopping waits up to ten
seconds (`REC_STOP_SECONDS`) for the recorders to close their files, then
kills any that hang. A second recording in the same minute gets its own
folder, such as `2026-01-05_1030-2`.

## Cleaning

`rec clean [path]` (and the start of `rec full`'s processing) subtracts the
call's echo from the mic. A recording without a call track keeps its mic as
it is. The speaker-to-mic delay is read from the clearest of
several stretches of the call, since a meeting often starts before anyone on
the call talks; when none is clear, cleaning assumes no delay and says so. A
system track that stopped early is treated as silence for the rest of the
recording, so the cleaned mic is always as long as the mic.

## Transcription

`rec transcribe [path]` (and the end of `rec full`) runs on the Apple GPU:

- Both tracks are transcribed with Parakeet TDT 0.6B v2 through MLX. Set
  `REC_ASR_MODEL=mlx-community/parakeet-tdt-0.6b-v3` for meetings that are not
  in English. The first run downloads the model (about 2.3 GB) into the
  Hugging Face cache.
- Before the mic track is transcribed, it is silenced wherever someone on the
  call is talking and the mic carries nothing louder than their echo. Your own
  voice, including when you talk over someone, is kept.
- Both tracks are diarized with pyannote on MPS (CPU when MPS is
  unavailable). Speakers are labelled `Speaker 1`, `Speaker 2`, … in order of
  first speech across both tracks, and a sentence is split where the speaker
  changes.

pyannote works out the number of speakers on the call itself. When you know
it, pass `--speakers N`, or a range with `--min-speakers N` and
`--max-speakers N`, for example `rec transcribe --speakers 3`.

### Remote, in-person and hybrid meetings

Record every meeting the same way; the transcript works out which kind it
was. People on the system track are on the call, and people on the mic are
in the room. The transcript opens with a line such as `Hybrid meeting. In the
room: Me, Speaker 2. On the call: Speaker 1.`

You are told apart from others in the room by a voice print. The recorder
learns it by itself from remote meetings, where the echo-gated mic hears only
you, and refines it with each one. Until a print exists, an in-person
transcript labels nobody `Me`. A voice heard for only a second or two may be
too little to recognise.

A mic word that the call's transcript also has at the same moment is echo
that the gate let through, and is dropped. In a remote meeting, a mic voice
heard mostly while the call is talking is you talking over someone, mixed
with their echo.

- `rec voice` shows the prints, and how many recordings taught each one.
- `rec voice learn [path...]` learns your print now, by default from the ten
  most recent recordings with call audio.
- `rec voice forget Me [path]` drops one recording's sample, or the whole
  print.

Prints are personal data, and stay on this Mac. They live in
`~/.local/share/dotfiles/recorder/voices.json` (`$REC_VOICES` overrides it),
readable only by you. Each print belongs to the diarization model that made
it, and a model change starts the prints over.

In a hybrid meeting, a person in the room who speaks while someone on the
call is talking may be cut by the echo gate when they are much quieter at
the mic than you, and one who mostly talks over the call is taken for you.
