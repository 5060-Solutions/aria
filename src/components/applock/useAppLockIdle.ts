import { useEffect } from "react";
import { useAppStore } from "../../stores/appStore";
import {
  lastAppActivity,
  noteAppActivity,
  useAppLockStore,
} from "../../stores/appLockStore";
import { shouldRelock } from "../../utils/appLock";

/** How often the idle clock is checked. Coarse on purpose: a minute of slack is fine. */
const IDLE_CHECK_MS = 10_000;

/**
 * Locks the app after the idle time, when the app lock is on. Activity is any
 * pointer or key input in the window.
 */
export function useAppLockIdle(): void {
  const enabled = useAppStore((s) => s.appLockEnabled);
  const idleMinutes = useAppStore((s) => s.appLockIdleMinutes);

  useEffect(() => {
    if (!enabled) return;
    const onActivity = () => noteAppActivity();
    window.addEventListener("pointerdown", onActivity, true);
    window.addEventListener("keydown", onActivity, true);
    const timer = window.setInterval(() => {
      const { locked, lock } = useAppLockStore.getState();
      // A call in progress or ringing is never locked out: the user must be
      // able to answer or hang up, whatever the idle clock says.
      const inCall = useAppStore.getState().activeCalls.length > 0;
      if (
        !inCall &&
        shouldRelock({
          enabled,
          locked,
          lastActivityMs: lastAppActivity(),
          nowMs: Date.now(),
          idleMinutes,
        })
      ) {
        lock();
      }
    }, IDLE_CHECK_MS);
    return () => {
      window.removeEventListener("pointerdown", onActivity, true);
      window.removeEventListener("keydown", onActivity, true);
      window.clearInterval(timer);
    };
  }, [enabled, idleMinutes]);
}
