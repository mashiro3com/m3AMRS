# Performance measurements (2026-12-20)

Machine: the author's Windows 11 PC (not the spec's reference 6-core / 16 GB machine), release build, CLI `restore process`
(all six modules, Neutral Restore preset, intensity 2.0, true-peak limiter, loudness trim, 24-bit WAV export).
Wall time includes decode, analysis, DSP, limiter, verification and export. Memory is the process peak working set.

| Input | Wall time | Real-time factor | Peak memory |
|---|---:|---:|---:|
| in.mp3, 3:28, 48 kHz stereo | 20.3 s | 10.3x | 538 MB |
| 19:00 WAV, 48 kHz stereo (processed in 60 s segments) | 111 s | 10.3x | 1.47 GB |
| 19:00 WAV with Maximizer (-10 LUFS) | 126 s | 9.0x | 1.88 GB |

Spec 18.4 targets: 4-minute song offline < 120 s (met, about 23 s); RSS <= 500 MB for a 5-minute song (the 3:28 export
peaks at 538 MB including a full copy of the source and the output; normal GUI use keeps one copy of the source, one
preview buffer and the caches).

Changes made because of these numbers:
- Files longer than 8 minutes are processed in 60-second segments (2 s context, 0.1 s cross-fade). Peak memory for the
  19-minute file dropped from 2.9 GB to 1.47 GB.
- The limiter's sliding-window average no longer allocates full-length helper arrays.
- Source-cutoff detection analyses at most 4 minutes from the middle of the file.

Not measured: GUI preview CPU load on a 6-core target, underruns over 30 minutes of playback, RSS of the GUI with a
20-minute file. The audio callback no longer takes locks; 0 underruns were reported in short GUI sessions.
