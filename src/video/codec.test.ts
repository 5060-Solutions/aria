import { describe, expect, it, vi, afterEach } from "vitest";
import { capabilities, encoderConfig, framePacket, RtpClock } from "./codec";

const callId = "8689db6a-d99f-4715-9567-7c9023f01b04";

describe("video bridge", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("offers only formats that both the encoder and decoder can carry, without capture", async () => {
    const camera = vi.fn();
    vi.stubGlobal("isSecureContext", true);
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: camera } });
    vi.stubGlobal("VideoFrame", vi.fn());
    vi.stubGlobal("EncodedVideoChunk", vi.fn());
    vi.stubGlobal("VideoEncoder", { isConfigSupported: async (config: VideoEncoderConfig) => ({ supported: true, config }) });
    vi.stubGlobal("VideoDecoder", { isConfigSupported: async ({ codec }: VideoDecoderConfig) => ({ supported: codec === "vp8" }) });
    expect(await capabilities()).toEqual({ h264: false, vp8: true });
    vi.stubGlobal("VideoEncoder", { isConfigSupported: async () => { throw Error("no encoder"); } });
    expect(await capabilities()).toEqual({ h264: false, vp8: false });
    expect(camera).not.toHaveBeenCalled();
    expect(encoderConfig("h264")).toMatchObject({
      codec: "avc1.42E01F", width: 640, height: 360, framerate: 24, latencyMode: "realtime", avc: { format: "annexb" },
    });
  });

  it("uses the native binary header and preserves capture times beyond 32 bits", () => {
    const bytes = new Uint8Array([0, 0, 0, 1, 0x65, 23]);
    const packet = framePacket({ callId, session: 0xbbeeff01, lease: 0x12345678 }, {
      byteLength: bytes.length, timestamp: 8_000_000_001,
      copyTo: (data) => (data as Uint8Array).set(bytes),
    });
    expect(new TextDecoder().decode(packet.subarray(0, 36))).toBe(callId);
    const view = new DataView(packet.buffer);
    expect(view.getUint32(36)).toBe(0xbbeeff01);
    expect(view.getUint32(40)).toBe(0x12345678);
    expect(view.getBigUint64(44)).toBe(8_000_000_001n);
    expect(packet.subarray(52)).toEqual(bytes);
  });

  it("unwraps a 90 kHz timestamp and rejects older pictures", () => {
    const clock = new RtpClock();
    expect(clock.microseconds(0xfffffff0)).toBe(0);
    expect(clock.microseconds(3734)).toBe(41667);
    expect(clock.microseconds(3734)).toBeNull();
    expect(clock.microseconds(3700)).toBeNull();
    expect(clock.microseconds(7484)).toBe(83333);
  });
});
