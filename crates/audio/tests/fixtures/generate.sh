#!/usr/bin/env bash
# Regenerates the encoded fixtures from synthesized tones. Needs ffmpeg with libvorbis and libmp3lame.
#
# `chirp.*`: 2 s, 44.1 kHz stereo (88 200 frames). Left sweeps from 200 to 1 200 Hz, so every
# instant is recognizable; right is a steady 440 Hz.
# `tone_mono_48k.flac`: 1 s, 48 kHz mono, 440 Hz.
set -euo pipefail
cd "$(dirname "$0")"

run() { ffmpeg -hide_banner -loglevel error -y -fflags +bitexact "$@"; }
exact=(-flags:a +bitexact -map_metadata -1)
chirp="aevalsrc=0.5*sin(2*PI*(200*t+250*t*t))|0.5*sin(2*PI*440*t):s=44100:d=2"

run -f lavfi -i "$chirp" "${exact[@]}" -c:a libvorbis -b:a 96k chirp.ogg
run -f lavfi -i "$chirp" "${exact[@]}" -c:a libmp3lame -b:a 128k chirp.mp3
run -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=48000:d=1" "${exact[@]}" \
    -c:a flac -sample_fmt s16 -compression_level 12 tone_mono_48k.flac
