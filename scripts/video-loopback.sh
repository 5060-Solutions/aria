#!/bin/sh
# Optional local codec proof. Only generated test images and loopback UDP
# are used. FFmpeg is test equipment, not part of the distributed app.
set -eu
cd "$(dirname "$0")/.."
ARIA_VIDEO_TEST_DIR=$(mktemp -d)
export ARIA_VIDEO_TEST_DIR
trap 'rm -rf "$ARIA_VIDEO_TEST_DIR"' EXIT
tmp=$ARIA_VIDEO_TEST_DIR
frames=54

encode() {
    ffmpeg -nostdin -loglevel error -f lavfi -i testsrc2=size=640x360:rate=24 \
        -frames:v "$frames" -g 24 -threads 1 -pix_fmt yuv420p "$@"
}
decode() {
    ffmpeg -nostdin -loglevel error -threads 1 -f "$1" -i "$2" \
        -threads 1 -pix_fmt yuv420p -f rawvideo "$3"
    test "$(wc -c < "$3" | tr -d ' ')" = "$((345600 * frames))"
}
encode -c:v libx264 -profile:v baseline -level:v 3.1 -x264-params 'bframes=0:keyint=24:repeat-headers=1' -f h264 "$tmp/h264.in"
encode -c:v libvpx -deadline realtime -auto-alt-ref 0 -f ivf "$tmp/vp8.in"
# Frame boundaries for raw Annex B. IVF includes a size for each picture.
ffprobe -v error -f h264 -show_entries packet=size -of csv=p=0 "$tmp/h264.in" > "$tmp/h264.sizes"
decode h264 "$tmp/h264.in" "$tmp/h264.ref"
decode ivf "$tmp/vp8.in" "$tmp/vp8.ref"
# Accept Cargo arguments for alternative test profiles or manifests.
if [ "$#" -eq 0 ]; then
    set -- --manifest-path src-tauri/Cargo.toml --locked --features ai-summaries
fi
cargo test "$@" --lib -- video_encoded_frame_loopback --ignored --test-threads=1 --nocapture
for side in a b; do
    for encrypted in false true; do
        result=$side.$encrypted
        decode h264 "$tmp/h264.$result.out" "$tmp/h264.$result.yuv"
        cmp "$tmp/h264.ref" "$tmp/h264.$result.yuv"
        decode ivf "$tmp/vp8.$result.out" "$tmp/vp8.$result.yuv"
        cmp "$tmp/vp8.ref" "$tmp/vp8.$result.yuv"
        printf '%s H.264 and VP8 frames match on endpoint %s (SRTP %s)\n' "$frames" "$side" "$encrypted"
    done
done
