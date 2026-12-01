import { describe, expect, it } from "vitest";
import {
  DEFAULT_APP_LOCK_IDLE_MINUTES,
  parseAppLockIdleMinutes,
  shouldRelock,
} from "./appLock";

const MINUTE = 60_000;

describe("parseAppLockIdleMinutes", () => {
  it("keeps an offered idle time", () => {
    expect(parseAppLockIdleMinutes("15")).toBe(15);
  });

  it("falls back to the default for anything else", () => {
    expect(parseAppLockIdleMinutes(null)).toBe(DEFAULT_APP_LOCK_IDLE_MINUTES);
    expect(parseAppLockIdleMinutes("7")).toBe(DEFAULT_APP_LOCK_IDLE_MINUTES);
    expect(parseAppLockIdleMinutes("soon")).toBe(DEFAULT_APP_LOCK_IDLE_MINUTES);
  });
});

describe("shouldRelock", () => {
  const base = { enabled: true, locked: false, lastActivityMs: 0, idleMinutes: 5 };

  it("relocks once the idle time has passed", () => {
    expect(shouldRelock({ ...base, nowMs: 5 * MINUTE })).toBe(true);
    expect(shouldRelock({ ...base, nowMs: 6 * MINUTE })).toBe(true);
  });

  it("does not relock before the idle time", () => {
    expect(shouldRelock({ ...base, nowMs: 5 * MINUTE - 1 })).toBe(false);
  });

  it("never relocks when the lock is off or already shut", () => {
    expect(shouldRelock({ ...base, enabled: false, nowMs: 60 * MINUTE })).toBe(false);
    expect(shouldRelock({ ...base, locked: true, nowMs: 60 * MINUTE })).toBe(false);
  });
});
