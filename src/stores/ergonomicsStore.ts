import { create } from "zustand";

/**
 * Power-user settings for the hardware and the OS: headset buttons, and
 * mirroring the OS Focus to the account's Do Not Disturb. Both are off by
 * default. Kept in localStorage, which is per-device and is the right place
 * for a preference: a headset is plugged into one machine.
 */

export const HEADSET_CONTROL_KEY = "aria_headset_control";
export const FOCUS_DND_KEY = "aria_focus_dnd";

function readFlag(key: string): boolean {
  try {
    return localStorage.getItem(key) === "true";
  } catch {
    // Private windows and blocked storage: the default is the safe answer.
    return false;
  }
}

function writeFlag(key: string, value: boolean): void {
  try {
    localStorage.setItem(key, String(value));
  } catch {
    // The setting still applies for this session.
  }
}

interface ErgonomicsState {
  headsetControl: boolean;
  focusDnd: boolean;
  setHeadsetControl: (on: boolean) => void;
  setFocusDnd: (on: boolean) => void;
}

export const useErgonomicsStore = create<ErgonomicsState>((set) => ({
  headsetControl: readFlag(HEADSET_CONTROL_KEY),
  focusDnd: readFlag(FOCUS_DND_KEY),
  setHeadsetControl: (on) => {
    writeFlag(HEADSET_CONTROL_KEY, on);
    set({ headsetControl: on });
  },
  setFocusDnd: (on) => {
    writeFlag(FOCUS_DND_KEY, on);
    set({ focusDnd: on });
  },
}));
