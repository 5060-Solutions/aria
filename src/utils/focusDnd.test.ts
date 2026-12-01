import { describe, expect, it } from "vitest";
import {
  NOT_OWNED,
  createSerialRunner,
  nextDndStep,
  ownershipKey,
  syncDnd,
  type DndSyncDeps,
  type DndSyncState,
  type FocusState,
} from "./focusDnd";
import type { Mailbox } from "./voicemail";

const ALICE: Mailbox = { accountId: "acct-a", apiUrl: "https://a.example", extension: "101", domain: "a.example" };
const BOB: Mailbox = { accountId: "acct-b", apiUrl: "https://b.example", extension: "202", domain: "b.example" };
const PREFIX = "aria_focus_dnd_owned";

/**
 * One device's world: an ownership store that survives between syncs (like
 * localStorage), each account's PBX flag, and a log of the PBX writes.
 */
function world() {
  const records = new Map<string, DndSyncState>();
  const pbx = new Map<string, boolean>([
    [ALICE.accountId, false],
    [BOB.accountId, false],
  ]);
  const writes: Array<{ account: string; value: boolean }> = [];
  const deps = (focus: FocusState): DndSyncDeps => ({
    ownership: {
      load: (key) => records.get(key) ?? NOT_OWNED,
      save: (key, state) => {
        records.set(key, state);
      },
    },
    readFocus: async () => focus,
    readPbxDnd: async (mailbox) => pbx.get(mailbox.accountId) ?? null,
    writePbxDnd: async (mailbox, value) => {
      writes.push({ account: mailbox.accountId, value });
      pbx.set(mailbox.accountId, value);
    },
  });
  return { records, pbx, writes, deps };
}

describe("syncDnd", () => {
  // The macOS permission prompt is shown from inside readFocus, so a sync
  // that is switched off must never reach it.
  it("never reads the OS Focus while the setting is off", async () => {
    const w = world();
    let reads = 0;
    const deps: DndSyncDeps = {
      ...w.deps("on"),
      readFocus: async () => {
        reads += 1;
        return "on";
      },
    };
    await syncDnd({ mailbox: ALICE, enabled: false, deps });
    expect(reads).toBe(0);
    await syncDnd({ mailbox: ALICE, enabled: true, deps });
    expect(reads).toBe(1);
  });

  it("restores only on the account that was changed", async () => {
    const w = world();
    await syncDnd({ mailbox: ALICE, enabled: true, deps: w.deps("on") });
    expect(w.pbx.get(ALICE.accountId)).toBe(true);

    // Focus ends while the app is signed in to Bob. Bob's flag is never
    // touched, and Alice's ownership waits for her account to come back.
    await syncDnd({ mailbox: BOB, enabled: true, deps: w.deps("off") });
    expect(w.writes).toEqual([{ account: "acct-a", value: true }]);
    expect(w.records.get(ownershipKey(PREFIX, ALICE))).toEqual({ owned: true, restoreTo: false });

    await syncDnd({ mailbox: ALICE, enabled: true, deps: w.deps("off") });
    expect(w.writes[w.writes.length - 1]).toEqual({ account: "acct-a", value: false });
    expect(w.pbx.get(ALICE.accountId)).toBe(false);
  });

  it("records ownership right after the PBX write, so a sync cut short still leaves it saved", async () => {
    // syncDnd has no cancel: whoever started it (the hook, possibly already
    // unmounted) still gets the record written once the PBX has accepted it.
    const w = world();
    await syncDnd({ mailbox: ALICE, enabled: true, deps: w.deps("on") });
    expect(w.records.get(ownershipKey(PREFIX, ALICE))).toEqual({ owned: true, restoreTo: false });
  });

  it("records nothing when the PBX write fails, so the next sync retries", async () => {
    const w = world();
    const deps = w.deps("on");
    const failing: DndSyncDeps = {
      ...deps,
      writePbxDnd: async () => {
        throw new Error("PBX unreachable");
      },
    };
    await expect(syncDnd({ mailbox: ALICE, enabled: true, deps: failing })).rejects.toThrow();
    expect(w.records.size).toBe(0);
  });

  it("gives the flag back when the setting is switched off, from the same account's record", async () => {
    const w = world();
    await syncDnd({ mailbox: ALICE, enabled: true, deps: w.deps("on") });
    await syncDnd({ mailbox: ALICE, enabled: false, deps: w.deps("on") });
    expect(w.writes.map((x) => x.value)).toEqual([true, false]);
    expect(w.records.get(ownershipKey(PREFIX, ALICE))).toEqual(NOT_OWNED);
  });
});

describe("ownershipKey", () => {
  it("differs for each account, extension and domain", () => {
    const keys = new Set([
      ownershipKey(PREFIX, ALICE),
      ownershipKey(PREFIX, BOB),
      ownershipKey(PREFIX, { ...ALICE, extension: "102" }),
    ]);
    expect(keys.size).toBe(3);
  });
});

describe("createSerialRunner", () => {
  it("never runs two tasks at once, even when the second is queued mid-flight", async () => {
    const run = createSerialRunner();
    let active = 0;
    let peak = 0;
    const task = (ms: number) => async () => {
      active += 1;
      peak = Math.max(peak, active);
      await new Promise((r) => setTimeout(r, ms));
      active -= 1;
    };
    await Promise.all([run(task(20)), run(task(1))]);
    expect(peak).toBe(1);
  });

  it("keeps running after a task throws", async () => {
    const run = createSerialRunner();
    await run(async () => {
      throw new Error("boom");
    }).catch(() => undefined);
    let ran = false;
    await run(async () => {
      ran = true;
    });
    expect(ran).toBe(true);
  });
});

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
