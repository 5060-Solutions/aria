import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import { appendCaptionLine, type CaptionLine } from "../utils/liveCaptions";
import { log } from "../utils/log";

/** What the backend counted while captioning a call. */
export interface CaptionStats {
  /** 20 ms audio frames the tap dropped because captions fell behind. */
  droppedFrames: number;
  /** Speech chunks skipped because the recognizer was still busy. */
  skippedChunks: number;
}

interface CaptionSettings {
  enabled: boolean;
  includeMine: boolean;
}

/** A copy of `map` without `key`. */
function without<T>(map: Record<string, T>, key: string): Record<string, T> {
  return Object.fromEntries(Object.entries(map).filter(([k]) => k !== key));
}

interface CaptionsState extends CaptionSettings {
  loaded: boolean;
  /** Caption lines by call id. In memory only. */
  lines: Record<string, CaptionLine[]>;
  /** The backend's reason captions are not running for a call, by call id. */
  notice: Record<string, string>;
  stats: Record<string, CaptionStats>;
  load: () => Promise<void>;
  setEnabled: (on: boolean) => Promise<void>;
  setIncludeMine: (on: boolean) => Promise<void>;
  addLine: (callId: string, line: CaptionLine) => void;
  setNotice: (callId: string, code: string | null) => void;
  setStats: (callId: string, stats: CaptionStats) => void;
  clearCall: (callId: string) => void;
}

/**
 * Live captions. The settings are the backend's: it refuses to start without
 * them, so what this shows is what it will do. Both are off by default, and
 * stay off if the backend cannot be reached.
 */
export const useCaptionsStore = create<CaptionsState>((set, get) => {
  async function save(next: CaptionSettings): Promise<boolean> {
    try {
      const saved = await invoke<CaptionSettings>("captions_set_settings", { settings: next });
      set({ enabled: saved.enabled, includeMine: saved.includeMine });
      return true;
    } catch (e) {
      log.warn("[captions] could not save settings:", e);
      return false;
    }
  }

  return {
    enabled: false,
    includeMine: false,
    loaded: false,
    lines: {},
    notice: {},
    stats: {},

    load: async () => {
      try {
        const s = await invoke<CaptionSettings>("captions_settings");
        set({ enabled: s.enabled, includeMine: s.includeMine, loaded: true });
      } catch (e) {
        log.warn("[captions] could not read settings:", e);
        set({ enabled: false, includeMine: false, loaded: true });
      }
    },

    setEnabled: async (on) => {
      const ok = await save({ enabled: on, includeMine: get().includeMine });
      if (ok && !on) set({ lines: {}, notice: {}, stats: {} });
    },

    setIncludeMine: async (on) => {
      await save({ enabled: get().enabled, includeMine: on });
    },

    addLine: (callId, line) =>
      set((s) => ({
        lines: { ...s.lines, [callId]: appendCaptionLine(s.lines[callId] ?? [], line) },
      })),

    setNotice: (callId, code) =>
      set((s) => {
        const rest = without(s.notice, callId);
        return { notice: code === null ? rest : { ...rest, [callId]: code } };
      }),

    setStats: (callId, stats) => set((s) => ({ stats: { ...s.stats, [callId]: stats } })),

    clearCall: (callId) =>
      set((s) => {
        return {
          lines: without(s.lines, callId),
          notice: without(s.notice, callId),
          stats: without(s.stats, callId),
        };
      }),
  };
});
