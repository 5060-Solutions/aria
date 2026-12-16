import { invoke } from "@tauri-apps/api/core";

export type Codec = "h264" | "vp8";
export type Capabilities = Record<Codec, boolean>;
export interface Track { callId: string; session: number }
export interface Status {
  offered: boolean;
  pending: boolean;
  requested: boolean;
  requestId: number | null;
  session: number | null;
  codec: Codec | null;
  encrypted: boolean;
  paused: boolean;
  canSend: boolean;
  canReceive: boolean;
  cameraOpen: boolean;
  stats: {
    sent: number; received: number; discarded: number; lost: number;
    late: number; invalid: number; pli: number; jitterMs: number;
    firstFrameMs: number | null; sinceFrameMs: number | null;
    senderReports: number; clockDriftMs: number;
  };
}

const WIDTH = 640;
const HEIGHT = 360;
const RATE = 24;
const MAX_FRAME_BYTES = 2 * 1024 * 1024;
const names: Record<Codec, string> = { h264: "avc1.42E01F", vp8: "vp8" };
export const disabled: Capabilities = { h264: false, vp8: false };

export function encoderConfig(codec: Codec, bitrate = 650_000): VideoEncoderConfig {
  return {
    codec: names[codec], width: WIDTH, height: HEIGHT, framerate: RATE,
    bitrate, latencyMode: "realtime",
    ...(codec === "h264" ? { avc: { format: "annexb" } } : {}),
  };
}

function decoderConfig(codec: Codec): VideoDecoderConfig {
  // H.264 without an avcC description expects Annex B with in-band SPS/PPS.
  return { codec: names[codec], optimizeForLatency: true };
}

async function supports(codec: Codec): Promise<boolean> {
  try {
    const encoder = await VideoEncoder.isConfigSupported(encoderConfig(codec));
    const decoder = await VideoDecoder.isConfigSupported(decoderConfig(codec));
    return !!encoder.supported && !!decoder.supported &&
      (codec !== "h264" || encoder.config?.avc?.format === "annexb");
  } catch {
    return false;
  }
}

/** No device enumeration or permission prompt during capability discovery. */
export async function capabilities(): Promise<Capabilities> {
  if (!globalThis.isSecureContext || !navigator.mediaDevices?.getUserMedia ||
      typeof VideoFrame === "undefined" || typeof EncodedVideoChunk === "undefined") return disabled;
  const [h264, vp8] = await Promise.all([supports("h264"), supports("vp8")]);
  return { h264, vp8 };
}

/** Raw bytes only. Keep in sync with SipManager::video_send. */
export function framePacket(
  target: Track & { lease: number },
  frame: Pick<EncodedVideoChunk, "byteLength" | "timestamp" | "copyTo">,
): Uint8Array<ArrayBuffer> {
  if (target.callId.length !== 36 || !target.lease || !target.session ||
      frame.byteLength < 1 || frame.byteLength > MAX_FRAME_BYTES) throw Error("Invalid video frame");
  const bytes = new Uint8Array(52 + frame.byteLength);
  new TextEncoder().encodeInto(target.callId, bytes.subarray(0, 36));
  const view = new DataView(bytes.buffer);
  view.setUint32(36, target.session);
  view.setUint32(40, target.lease);
  view.setBigUint64(44, BigInt(frame.timestamp));
  frame.copyTo(bytes.subarray(52));
  return bytes;
}

/** Rebase and unwrap the remote 90 kHz clock for WebCodecs. */
export class RtpClock {
  private last: number | undefined;
  private ticks = 0;

  microseconds(timestamp: number): number | null {
    if (this.last !== undefined) {
      const delta = (timestamp - this.last) | 0;
      if (delta <= 0) return null;
      this.ticks += delta;
    }
    this.last = timestamp;
    return Math.round(this.ticks * 1_000_000 / 90_000);
  }
}

/**
 * No picture passes through React state, the Tauri event bus, or JSON.
 * At most two frames in the encoder, one IPC write in flight. Skipping a
 * captured picture is fine. Losing an encoded one requires a keyframe.
 */
export function sendVideo(stream: MediaStream, codec: Codec, target: Track & { lease: number }, failure: () => void) {
  const source = document.createElement("video");
  source.muted = source.playsInline = true;
  const surface = document.createElement("canvas");
  surface.width = WIDTH;
  surface.height = HEIGHT;
  const ctx = surface.getContext("2d", { alpha: false });
  if (!ctx) throw Error("No video canvas");

  let stopped = false;
  let writing = false;
  let refresh = true;
  let lastKey = 0;
  let next = 0;
  let callback = 0;
  let bitrate = 650_000;
  let congestion = 0;
  let sample = performance.now();
  let lastEncoded = sample;
  const fail = () => { if (!stopped) failure(); };
  const encoder = new VideoEncoder({
    error: fail,
    output(chunk) {
      if (stopped) return;
      if (writing || performance.now() * 1000 - chunk.timestamp > 200_000) {
        congestion++;
        refresh = true;
        return;
      }
      try {
        writing = true;
        lastEncoded = performance.now();
        void invoke<boolean>("sip_video_send", framePacket(target, chunk))
          .then((needKeyframe) => { refresh ||= needKeyframe; })
          .catch(fail).finally(() => { writing = false; });
      } catch { fail(); }
    },
  });

  const frameCallback = typeof source.requestVideoFrameCallback === "function";
  const schedule = () => {
    callback = frameCallback ? source.requestVideoFrameCallback(capture) : requestAnimationFrame(capture);
  };
  function capture(now: number) {
    if (stopped || !ctx) return;
    schedule();
    if (now + 1 < next || !source.videoWidth || !source.videoHeight) return;
    next = Math.max(next + 1000 / RATE, now + 1000 / RATE / 2);
    if (encoder.encodeQueueSize >= 2 || writing) { congestion++; return; }
    try {
      // Back off on a slow encoder/bridge. Gradually restore quality when
      // the queue drains. Recording and voice work never wait for this loop.
      if (now - sample >= 2_000) {
        const desired = congestion > 6 ? 300_000 : Math.min(650_000, bitrate + 75_000);
        if (desired !== bitrate) {
          bitrate = desired;
          encoder.configure(encoderConfig(codec, bitrate));
          refresh = true;
        }
        congestion = 0;
        sample = now;
      }
      const scale = Math.max(WIDTH / source.videoWidth, HEIGHT / source.videoHeight);
      const w = WIDTH / scale;
      const h = HEIGHT / scale;
      ctx.drawImage(source, (source.videoWidth - w) / 2, (source.videoHeight - h) / 2, w, h, 0, 0, WIDTH, HEIGHT);
      const frame = new VideoFrame(surface, { timestamp: Math.round(now * 1000) });
      try {
        const keyFrame = refresh || now - lastKey >= 1_000;
        encoder.encode(frame, { keyFrame });
        if (keyFrame) lastKey = now;
        refresh = false;
      } finally { frame.close(); }
    } catch { fail(); }
  }
  // A suspended track can stop delivering callbacks without firing ended.
  const watchdog = window.setInterval(() => {
    if (performance.now() - lastEncoded > 5_000) fail();
  }, 1_000);
  const stop = () => {
    stopped = true;
    clearInterval(watchdog);
    if (frameCallback) source.cancelVideoFrameCallback(callback);
    else cancelAnimationFrame(callback);
    source.pause();
    source.srcObject = null;
    if (encoder.state !== "closed") encoder.close();
    surface.width = 0;
  };
  try {
    encoder.configure(encoderConfig(codec));
    source.srcObject = stream;
    void source.play().then(() => { if (!stopped) schedule(); }).catch(fail);
  } catch (error) {
    stop();
    throw error;
  }
  return stop;
}

/** A single outstanding read. Never queue unbounded decode work or present
 * an old image after hold, tab changes or a peer's camera turning off. */
export function receiveVideo(canvas: HTMLCanvasElement, codec: Codec, target: Track, visible: (ready: boolean) => void) {
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) return;
  let stopped = false;
  let shown = false;
  let refresh = true;
  let needsKey = true;
  let lastFrame = 0;
  let clock = new RtpClock();
  let decoder: VideoDecoder | undefined;
  const clear = () => {
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    if (shown && !stopped) visible(false);
    shown = false;
  };
  const reset = () => {
    if (decoder && decoder.state !== "closed") decoder.close();
    decoder = undefined;
    refresh = needsKey = true;
    clock = new RtpClock();
    clear();
  };
  const create = () => {
    const current = new VideoDecoder({
      error: () => { if (current === decoder) reset(); },
      output(frame) {
        try {
          if (stopped || current !== decoder) return;
          const width = frame.displayWidth;
          const height = frame.displayHeight;
          if (!width || !height || width * height > 1920 * 1080) { reset(); return; }
          if (canvas.width !== width || canvas.height !== height) {
            canvas.width = width;
            canvas.height = height;
          }
          ctx.drawImage(frame, 0, 0);
          lastFrame = performance.now();
          if (!shown) visible(true);
          shown = true;
        } catch { reset(); } finally { frame.close(); }
      },
    });
    current.configure(decoderConfig(codec));
    return current;
  };

  const watch = window.setInterval(() => {
    if (shown && performance.now() - lastFrame > 1_250) reset();
  }, 300);
  const read = async () => {
    while (!stopped) {
      const request = refresh;
      refresh = false;
      let bytes: ArrayBuffer;
      try {
        bytes = await invoke<ArrayBuffer>("sip_video_read", { ...target, refresh: request });
      } catch { reset(); return; }
      if (stopped) return;
      if (!bytes.byteLength) {
        // A reader left by a view switch may still own the previous read.
        await new Promise((done) => setTimeout(done, 12));
        continue;
      }
      if (bytes.byteLength < 6 || bytes.byteLength > MAX_FRAME_BYTES + 4101) { reset(); continue; }
      const data = new DataView(bytes);
      const key = data.getUint8(0) === 1;
      if (needsKey && !key) continue;
      if (decoder && decoder.decodeQueueSize >= 2) { reset(); continue; }
      const timestamp = clock.microseconds(data.getUint32(1));
      if (timestamp === null) continue;
      try {
        decoder ??= create();
        decoder.decode(new EncodedVideoChunk({
          type: key ? "key" : "delta", timestamp, data: new Uint8Array(bytes, 5),
        }));
        needsKey = false;
      } catch { reset(); }
    }
  };
  void read();
  return () => {
    stopped = true;
    clearInterval(watch);
    reset();
  };
}
