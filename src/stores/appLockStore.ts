import { create } from "zustand";

interface AppLockState {
  /** True while the app is closed behind the OS user check. */
  locked: boolean;
  lock: () => void;
  unlock: () => void;
}

/**
 * When the user was last active, in epoch milliseconds. Kept outside the store:
 * it changes on every key and pointer event, and no component renders from it.
 */
let lastActivityMs = Date.now();

/** Records user activity, which restarts the idle clock. */
export function noteAppActivity(): void {
  lastActivityMs = Date.now();
}

/** When the user was last active, in epoch milliseconds. */
export function lastAppActivity(): number {
  return lastActivityMs;
}

/** Whether the app is locked, and how to lock or unlock it. */
export const useAppLockStore = create<AppLockState>((set) => ({
  locked: false,
  lock: () => set({ locked: true }),
  unlock: () => {
    noteAppActivity();
    set({ locked: false });
  },
}));
