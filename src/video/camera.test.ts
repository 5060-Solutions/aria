import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import type { Status } from "./codec";
import {
  confirmPreview, openPreview, reconcileVideo, stopCamera, useVideoStore, videoEligible,
} from "./camera";

const { invoke, send, terminate } = vi.hoisted(() => ({
  invoke: vi.fn(), send: vi.fn(), terminate: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("./codec", () => ({ sendVideo: send }));

const preview = { action: "answer", callId: "a" } as const;
const connected = { callId: "a", canSend: true, codec: "vp8", session: 42, paused: false } as const;
const state = (changes: Partial<Status> = {}) => ({ ...connected, ...changes }) as Status & {callId: string};
function device() {
  const track = Object.assign(new EventTarget(), {
    readyState: "live", stop: vi.fn(), getSettings: () => ({ deviceId: "device" }),
  });
  const stream = { getTracks: () => [track], getVideoTracks: () => [track] } as unknown as MediaStream;
  return { track, stream };
}

describe("camera consent", () => {
  const getUserMedia = vi.fn();
  beforeEach(() => {
    vi.resetAllMocks();
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia, enumerateDevices: async () => [] } });
    vi.stubGlobal("document", { hidden: false });
    invoke.mockResolvedValue(121);
    send.mockReturnValue(terminate);
    useVideoStore.setState({ feature: "ready", status: null });
  });
  afterEach(() => { stopCamera(); vi.useRealTimers(); vi.unstubAllGlobals(); });

  it("keeps the camera off while disabled or on receipt of a video request", async () => {
    useVideoStore.setState({ feature: "off" });
    await openPreview(preview);
    await reconcileVideo(state({ requested: true }), true);
    expect(getUserMedia).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("stops a late permission grant after cancel without binding it to a new invitation", async () => {
    const { stream, track } = device();
    getUserMedia.mockResolvedValue(stream);
    const opened = openPreview(preview);
    stopCamera("a");
    await opened;
    expect(track.stop).toHaveBeenCalled();
    expect(useVideoStore.getState().stream).toBeNull();
    expect(confirmPreview(preview, "a")).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });

  it("previews locally, then needs a click and negotiated sender before any encoded frame", async () => {
    const { stream, track } = device();
    getUserMedia.mockResolvedValue(stream);
    await openPreview(preview);
    expect(getUserMedia).toHaveBeenCalledWith(expect.objectContaining({ audio: false }));
    expect(invoke).not.toHaveBeenCalled();
    const activate = confirmPreview(preview, "a");
    await reconcileVideo(state(), true);
    expect(send).not.toHaveBeenCalled();
    activate?.();
    await reconcileVideo(state({ pending: true, session: null }), true);
    expect(send).not.toHaveBeenCalled();
    await reconcileVideo(state(), true);
    expect(send).toHaveBeenCalledWith(stream, "vp8", { callId: "a", session: 42, lease: 121 }, expect.any(Function));
    await reconcileVideo(state({ paused: true }), true);
    expect(terminate).toHaveBeenCalled();
    expect(track.stop).toHaveBeenCalled();
    expect(invoke).toHaveBeenLastCalledWith("sip_video_camera", { callId: "a", session: 42, enabled: false });
    await reconcileVideo(state(), true);
    expect(send).toHaveBeenCalledTimes(1);
  });

  it.each(["mute", "ended"])("revokes capture immediately on track %s", async (event) => {
    const { stream, track } = device();
    getUserMedia.mockResolvedValue(stream);
    await openPreview(preview);
    confirmPreview(preview, "a")?.();
    await reconcileVideo(state(), true);
    track.dispatchEvent(new Event(event));
    expect(track.stop).toHaveBeenCalled();
    expect(terminate).toHaveBeenCalled();
    expect(useVideoStore.getState().owner).toBeNull();
  });

  it("clears the audio fallback without hiding a more recent notice or restarting the camera", async () => {
    vi.useFakeTimers();
    getUserMedia.mockResolvedValue(device().stream);
    await openPreview(preview);
    confirmPreview(preview, "a")?.();
    await reconcileVideo(state({ session: null }), true);
    expect(useVideoStore.getState().notice?.key).toBe("video.audioOnly");
    expect(useVideoStore.getState().owner).toBeNull();
    vi.advanceTimersByTime(3000);

    const retry = device();
    getUserMedia.mockResolvedValue(retry.stream);
    await openPreview(preview);
    confirmPreview(preview, "a")?.();
    retry.track.dispatchEvent(new Event("ended"));
    vi.advanceTimersByTime(3000);
    expect(useVideoStore.getState().notice?.key).toBe("video.stopped");
    vi.advanceTimersByTime(3000);
    expect(useVideoStore.getState().notice).toBeNull();
    expect(getUserMedia).toHaveBeenCalledTimes(2);
    expect(send).not.toHaveBeenCalled();
  });

  it("refuses emergency numbers and feature codes after URI decoding", () => {
    for (const uri of ["sip:+911@pbx","sip:%31%31%32@pbx","sip:*11@pbx","sip:101%23@pbx"]) {
      expect(videoEligible(uri)).toBe(false);
    }
    expect(videoEligible("sips:Alice@host.test")).toBe(true);
  });
});
