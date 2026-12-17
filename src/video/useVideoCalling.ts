import { useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useAppStore } from "../stores/appStore";
import { useAppLockStore } from "../stores/appLockStore";
import { capabilities, disabled, type Status } from "./codec";
import { reconcileVideo, stopCamera, useVideoStore } from "./camera";

/** Install only in the main app. The debug window must never own devices. */
export function useVideoCalling() {
  const enabled = useAppStore((s) => s.videoEnabled);
  const callId = useAppStore((s) => s.activeCall?.id);
  const state = useAppStore((s) => s.activeCall?.state);
  const ready = useVideoStore((s) => s.feature === "ready");

  useEffect(() => {
    let cancelled = false;
    const configure = async () => {
      stopCamera();
      useVideoStore.setState({ feature: enabled ? "checking" : "off", status: null });
      const caps = enabled ? await capabilities() : disabled;
      if (cancelled) return;
      try {
        // The native side also checks the window and app origin. Do not
        // offer any device UI until that gate has succeeded.
        await invoke("sip_video_configure", { capabilities: caps });
        if (enabled && !cancelled) {
          useVideoStore.setState({ feature: caps.h264 || caps.vp8 ? "ready" : "unavailable" });
        }
      } catch {
        if (enabled && !cancelled) useVideoStore.setState({ feature: "unavailable" });
      }
    };
    void configure();
    return () => { cancelled = true; stopCamera(); };
  }, [enabled]);

  useEffect(() => {
    if (!enabled || !ready) return;
    const onHide = () => { if (document.hidden) stopCamera(); };
    const stop = () => stopCamera();
    const unlock = useAppLockStore.subscribe((s) => { if (s.locked) stopCamera(); });
    const unsubscribe = useAppStore.subscribe((s) => {
      const { owner, preview } = useVideoStore.getState();
      if (!owner && !preview) return;
      const active = s.activeCall;
      if (!s.videoEnabled || !s.setupComplete) return stopCamera();
      if (preview?.action === "dial") {
        if (s.currentView !== "dialer" || s.activeAccountId !== preview.accountId ||
            s.dialInput !== preview.input || (preview.direct && !s.directSipEnabled) ||
            (active && active.state !== "ended" && active.state !== "idle")) stopCamera();
        return;
      }
      if (!active || active.id !== (owner ?? preview?.callId) || active.held ||
          ["held", "idle", "ended", "conferenced"].includes(active.state) ||
          (preview?.action === "answer" && active.state !== "incoming")) stopCamera();
    });
    window.addEventListener("pagehide", stop);
    document.addEventListener("visibilitychange", onHide);
    return () => {
      unsubscribe();
      unlock();
      window.removeEventListener("pagehide", stop);
      document.removeEventListener("visibilitychange", onHide);
      stopCamera();
    };
  }, [enabled, ready]);

  useEffect(() => {
    if (!enabled || !ready || !callId || !state || state === "idle" || state === "ended") {
      useVideoStore.setState({ status: null });
      return;
    }
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const status = await invoke<Status>("sip_video_status", { callId });
        if (cancelled) return;
        await reconcileVideo({ ...status, callId }, state === "connected");
      } catch {
        if (!cancelled) {
          stopCamera(callId);
          useVideoStore.setState({ status: null });
        }
      }
      if (!cancelled) timer = setTimeout(poll, 350);
    };
    void poll();
    return () => { cancelled = true; clearTimeout(timer); };
  }, [callId, state, enabled, ready]);
}
