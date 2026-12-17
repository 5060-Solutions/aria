import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { isEmergencyNumber } from "../utils/sipUri";
import type { Status, Track } from "./codec";
import { sendVideo } from "./codec";

export type Preview =
  | { action: "dial"; input: string; accountId: string | null; provider: string | null; direct: string | null; name?: string }
  | { action: "answer" | "request"; callId: string }
  | { action: "respond"; callId: string; requestId: number }
  | { action: "resume"; callId: string; session: number };

type CallStatus = Status & { callId: string };
interface VideoState {
  feature: "off" | "checking" | "ready" | "unavailable";
  status: CallStatus | null;
  preview: Preview | null;
  owner: string | null;
  stream: MediaStream | null;
  devices: MediaDeviceInfo[];
  error: boolean;
  notice: { callId: string; key: "video.audioOnly" | "video.stopped" } | null;
}

/** Neither images nor camera identifiers belong in the persisted app store. */
const idle = { notice: null, preview: null, owner: null, stream: null, devices: [], error: false };
export const useVideoStore = create<VideoState>(() => ({ feature: "off", status: null, ...idle }));
export function useVideoStatus(callId: string | undefined) {
  return useVideoStore((v) => v.status?.callId === callId ? v.status : null);
}

export function videoEligible(uri: string): boolean {
  try {
    const user = decodeURIComponent(uri.replace(/^sips?:/i, "").split("@")[0]);
    return !!user && !/[*#]/.test(user) && !isEmergencyNumber(user.replace(/[+(). -]/g, ""));
  } catch { return false; }
}

// Feedback for a single attempt. A retry or a different call may already
// have replaced it by the time this timer fires.
function showNotice(callId: string, key: NonNullable<VideoState["notice"]>["key"]) {
  const notice = { callId, key };
  useVideoStore.setState({ notice });
  setTimeout(() => {
    if (useVideoStore.getState().notice === notice) useVideoStore.setState({ notice: null });
  }, 5000);
}

let generation = 0;
let approved: { active: boolean; session?: number; started?: boolean } | undefined;
let stopSending: (() => void) | undefined;

function revoke(track: Track) {
  void invoke("sip_video_camera", { ...track, enabled: false }).catch(() => {});
}

export function stopCamera(callId?: string) {
  const { owner, stream, preview } = useVideoStore.getState();
  if (callId && owner !== callId && (!preview || preview.action === "dial" || preview.callId !== callId)) return;
  generation++;
  const session = approved?.session;
  approved = undefined;
  const stop = stopSending;
  stopSending = undefined;
  stream?.getTracks().forEach((track) => track.stop());
  if (owner && session) revoke({ callId: owner, session });
  stop?.();
  useVideoStore.setState(idle);
}

/** This is the only call to getUserMedia for calls. Only preview buttons
 * and an explicit camera selection invoke it, never a render or SIP event. */
export async function openPreview(preview: Preview, deviceId?: string) {
  if (useVideoStore.getState().feature !== "ready" || document.hidden) return;
  stopCamera();
  const current = generation;
  useVideoStore.setState({ preview });
  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: false,
      video: {
        width: { ideal: 640 }, height: { ideal: 360 }, frameRate: { ideal: 24, max: 24 },
        ...(deviceId ? { deviceId: { exact: deviceId } } : {}),
      },
    });
    const track = stream.getVideoTracks()[0];
    if (current !== generation || document.hidden || !track || track.readyState !== "live") {
      stream.getTracks().forEach((t) => t.stop());
      if (current === generation) stopCamera();
      return;
    }
    const lost = () => {
      if (generation === current) {
        const { owner } = useVideoStore.getState();
        stopCamera();
        if (owner) showNotice(owner, "video.stopped");
        else useVideoStore.setState({ preview, error: true });
      }
    };
    track.addEventListener("ended", lost, { once: true });
    track.addEventListener("mute", lost, { once: true });
    useVideoStore.setState({ stream });
    // Ask only after permission. Never persist device names or selections.
    const devices = await navigator.mediaDevices.enumerateDevices().catch(() => []);
    if (generation === current) useVideoStore.setState({ devices: devices.filter((d) => d.kind === "videoinput") });
  } catch {
    if (current === generation) {
      stopCamera();
      useVideoStore.setState({ preview, error: true });
    }
  }
}

/** A click binds approval to this preview and this call, exactly once.
 * Activation waits until the corresponding signaling command succeeds. */
export function confirmPreview(preview: Preview, callId: string): (() => void) | null {
  const v = useVideoStore.getState();
  if (v.feature !== "ready" || v.preview !== preview || document.hidden ||
      (preview.action !== "dial" && preview.callId !== callId) ||
      v.stream?.getVideoTracks()[0]?.readyState !== "live") return null;
  const permission = { active: false, session: preview.action === "resume" ? preview.session : undefined };
  approved = permission;
  useVideoStore.setState({ owner: callId, preview: null, devices: [] });
  return () => { if (approved === permission) permission.active = true; };
}

/** In particular, a new track, hold, or a revoked native lease cannot
 * automatically restart capture. A new preview and click are required. */
export async function reconcileVideo(next: CallStatus, connected: boolean) {
  useVideoStore.setState({ status: next });
  const { owner, stream, preview } = useVideoStore.getState();
  if (preview && preview.action !== "dial" && preview.callId === next.callId) {
    if (next.paused ||
        (preview.action === "respond" && next.requestId !== preview.requestId) ||
        (preview.action === "resume" && next.session !== preview.session) ||
        (preview.action === "answer" && !next.offered) ||
        (preview.action === "request" && (next.session || next.requested))) stopCamera();
  }
  if (!owner || owner !== next.callId || !stream || !approved) return;
  if (next.paused || document.hidden || (approved.session && next.session !== approved.session)) {
    stopCamera();
    return;
  }
  if (!approved.active || !connected || next.pending) return;
  if (!next.session || !next.codec || !next.canSend) {
    stopCamera();
    if (!next.session) showNotice(owner, "video.audioOnly");
    return;
  }
  if (approved.started) {
    if (!next.cameraOpen) stopCamera();
    return;
  }
  const current = generation;
  approved.session = next.session;
  approved.started = true;
  const target = { callId: owner, session: next.session };
  const failure = () => {
    if (current === generation) {
      stopCamera();
      showNotice(owner, "video.stopped");
    }
  };
  try {
    const lease = await invoke<number>("sip_video_camera", { ...target, enabled: true });
    if (generation !== current || !lease) {
      if (generation !== current) revoke(target);
      else failure();
      return;
    }
    stopSending = sendVideo(stream, next.codec, { ...target, lease }, failure);
  } catch { failure(); }
}
