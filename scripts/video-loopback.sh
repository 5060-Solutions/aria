#!/bin/sh
# Optional local codec proof. Only generated test images and loopback UDP
# are used. FFmpeg is test equipment, not part of the distributed app.
set -eu
cd "$(dirname "$0")/.."
ARIA_VIDEO_TEST_DIR=$(mktemp -d)
export ARIA_VIDEO_TEST_DIR
trap 'rm -rf "$ARIA_VIDEO_TEST_DIR"' EXIT
tmp=$ARIA_VIDEO_TEST_DIR

encode() {
    ffmpeg -nostdin -loglevel error -f lavfi -i testsrc2=size=640x360:rate=24 \
        -frames:v 1 -threads 1 -pix_fmt yuv420p "$@"
}
decode() {
    ffmpeg -nostdin -loglevel error -threads 1 -f "$1" -i "$2" \
        -frames:v 1 -threads 1 -pix_fmt yuv420p -f rawvideo "$3"
    test "$(wc -c < "$3" | tr -d ' ')" = 345600
}
encode -c:v libx264 -profile:v baseline -level:v 3.1 -x264-params 'bframes=0:keyint=24:repeat-headers=1' -f h264 "$tmp/h264.in"
encode -c:v libvpx -deadline realtime -f ivf "$tmp/stream.ivf"
# The VP8 packetizer expects the encoded picture without IVF framing.
dd if="$tmp/stream.ivf" of="$tmp/vp8.in" bs=1 skip=44 2>/dev/null
decode h264 "$tmp/h264.in" "$tmp/h264.ref"
decode ivf "$tmp/stream.ivf" "$tmp/vp8.ref"
(
    cd src-tauri
    cargo test --locked --features ai-summaries --lib -- video_encoded_frame_loopback --ignored --test-threads=1
)
for side in a b; do
    for encrypted in false true; do
        result=$side.$encrypted
        decode h264 "$tmp/h264.$result.out" "$tmp/h264.$result.yuv"
        cmp "$tmp/h264.ref" "$tmp/h264.$result.yuv"
        {
            head -c 44 "$tmp/stream.ivf"
            cat "$tmp/vp8.$result.out"
        } > "$tmp/$result.ivf"
        decode ivf "$tmp/$result.ivf" "$tmp/vp8.$result.yuv"
        cmp "$tmp/vp8.ref" "$tmp/vp8.$result.yuv"
        printf 'H.264 and VP8 match on endpoint %s (SRTP %s)\n' "$side" "$encrypted"
    done
done
