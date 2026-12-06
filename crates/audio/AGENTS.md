# crates/audio (package `nota-audio`)

Audio pipeline, `#![forbid(unsafe_code)]`, host and device. Outline: `rg -m1 -N '^//!' crates/audio/src`.

- `pool`: `BlockPool` between the audio and the card thread (5 × 16 KiB); `capture`: the capture session and writer;
  `playback`: the playback session; `fade`: raised-cosine fades; `preroll`: the instant record's ring (skips `MIC_SETTLE`, fades 10 ms in, handed to the capture or discarded); `tone`: the confirmation tones (also a chunk at a time, `sine_tone_chunk`, for a record wake: the `f64` sine of the whole tone would hold the microphone up), the reminder bell and the low-battery warning, the falling pair chosen by ear; `pcm`: the audio ports
  and sample helpers; `continuity`: the counter check; `probe`: the tone probe; `LevelMeter`: the recording band's
  peak.
- The code here runs on the `audio` thread on the device: **no logging, no formatting, no card or flash work**, and no
  long per-sample `pow` loops (compute once). Hardware audio facts are in `crates/platform/AGENTS.md`.
