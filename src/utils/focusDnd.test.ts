import { describe, expect, it } from "vitest";
import { NOT_OWNED, nextDndStep, type DndSyncState } from "./focusDnd";

const on = { enabled: true, focus: "on" as const, pbxDnd: false };

describe("nextDndStep", () => {
  it("sets Do Not Disturb when Focus turns on and the account had it off", () => {
    const step = nextDndStep(NOT_OWNED, on);
    expect(step.command).toEqual({ kind: "set", value: true });
    expect(step.state).toEqual({ owned: true, restoreTo: false });
  });

  it("restores the flag when Focus turns off", () => {
    const owned: DndSyncState = { owned: true, restoreTo: false };
    const step = nextDndStep(owned, { ...on, focus: "off", pbxDnd: true });
    expect(step.command).toEqual({ kind: "set", value: false });
    expect(step.state).toEqual(NOT_OWNED);
  });

  it("leaves a Do Not Disturb the user already set alone, both ways", () => {
    const already = nextDndStep(NOT_OWNED, { ...on, pbxDnd: true });
    expect(already.command).toBeNull();
    expect(already.state.owned).toBe(false);

    // Focus ends later: the sync never owned it, so it does not clear it.
    const later = nextDndStep(already.state, { ...on, focus: "off", pbxDnd: true });
    expect(later.command).toBeNull();
  });

  it("does nothing while Focus stays on", () => {
    const owned: DndSyncState = { owned: true, restoreTo: false };
    const step = nextDndStep(owned, { ...on, pbxDnd: true });
    expect(step.command).toBeNull();
    expect(step.state).toBe(owned);
  });

  it("never changes anything when the OS cannot say", () => {
    const owned: DndSyncState = { owned: true, restoreTo: false };
    const step = nextDndStep(owned, { ...on, focus: "unknown" });
    expect(step.command).toBeNull();
    expect(step.state).toBe(owned);
    expect(nextDndStep(NOT_OWNED, { ...on, pbxDnd: null }).command).toBeNull();
  });

  it("is off by default: a disabled sync sets nothing", () => {
    const step = nextDndStep(NOT_OWNED, { ...on, enabled: false });
    expect(step.command).toBeNull();
  });

  it("gives the flag back when the setting is switched off mid-Focus", () => {
    const owned: DndSyncState = { owned: true, restoreTo: false };
    const step = nextDndStep(owned, { ...on, enabled: false, pbxDnd: true });
    expect(step.command).toEqual({ kind: "set", value: false });
    expect(step.state).toEqual(NOT_OWNED);
  });

  it("a full Focus session sets then restores exactly once", () => {
    const steps = [
      nextDndStep(NOT_OWNED, { enabled: true, focus: "on", pbxDnd: false }),
      nextDndStep({ owned: true, restoreTo: false }, { enabled: true, focus: "on", pbxDnd: true }),
      nextDndStep({ owned: true, restoreTo: false }, { enabled: true, focus: "off", pbxDnd: true }),
      nextDndStep(NOT_OWNED, { enabled: true, focus: "off", pbxDnd: false }),
    ];
    expect(steps.map((s) => s.command?.value ?? null)).toEqual([true, null, false, null]);
  });
});
