import { beforeEach, describe, expect, it, vi } from "vitest";

vi.hoisted(() => {
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: { matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }), addEventListener: () => {}, removeEventListener: () => {} },
  });
  const mem = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => void mem.set(k, v), removeItem: (k: string) => void mem.delete(k), clear: () => mem.clear() },
  });
});
const invoke = vi.hoisted(() => vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>(async () => undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));
vi.mock("i18next", () => ({ default: { t: (k: string) => k } }));

import { answerOriginateLeg, declineIfBusy, sipMute } from "./useSip";
import { useAppStore } from "../stores/appStore";
import { useToastStore } from "../stores/toastStore";
import type { ActiveCall } from "../types/sip";

const call = (over: Partial<ActiveCall>): ActiveCall =>
  ({
    id: "live",
    accountId: "a",
    remoteUri: "sip:1002@x",
    state: "connected",
    direction: "outbound",
    startTime: 0,
    muted: false,
    held: false,
    recording: false,
    hasEarlyMedia: false,
    ...over,
  }) as ActiveCall;

const incoming = (over: Record<string, unknown> = {}) =>
  ({ callId: "in1", accountId: "a", remoteUri: "sip:pbx@x", state: "incoming", ...over }) as never;

describe("answering the originate leg", () => {
  beforeEach(() => invoke.mockReset().mockResolvedValue(undefined));

  it("mutes the microphone before it answers", async () => {
    await answerOriginateLeg("o1");
    expect(invoke.mock.calls.map((c) => [c[0], (c[1] as { mute?: boolean }).mute])).toEqual([
      ["sip_mute", true],
      ["sip_answer", undefined],
    ]);
  });

  it("unmutes again, and says so, when it cannot be answered", async () => {
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "sip_answer") throw new Error("no");
      return undefined;
    });
    await expect(answerOriginateLeg("o1")).rejects.toThrow("no");
    expect(invoke).toHaveBeenLastCalledWith("sip_mute", { callId: "o1", mute: false });
  });
});

describe("the originate leg is never unmuted", () => {
  beforeEach(() => {
    invoke.mockReset().mockResolvedValue(undefined);
    useAppStore.setState({ activeCalls: [call({ id: "o1", originateId: "x", originateTo: "1002" }), call({ id: "p1" })] });
  });

  it("refuses to unmute it, whoever asks", async () => {
    await sipMute("o1", false);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("still mutes it, and handles other calls as usual", async () => {
    await sipMute("o1", true);
    await sipMute("p1", false);
    expect(invoke).toHaveBeenCalledWith("sip_mute", { callId: "o1", mute: true });
    expect(invoke).toHaveBeenCalledWith("sip_mute", { callId: "p1", mute: false });
  });
});

describe("a second incoming call while busy", () => {
  beforeEach(() => {
    invoke.mockReset().mockResolvedValue(undefined);
    useToastStore.setState({ current: null, queue: [] });
    useAppStore.setState({ activeCalls: [call({}) ], callHistory: [] });
  });

  it("is declined and filed as missed when it is an ordinary call", () => {
    expect(declineIfBusy(incoming())).toBe(true);
    expect(invoke).toHaveBeenCalledWith("sip_hangup", { callId: "in1" });
    expect(useAppStore.getState().callHistory.map((h) => [h.id, h.missed])).toEqual([["in1", true]]);
    expect(useToastStore.getState().current).toBeNull();
  });

  it("is declined without a history row, and with a notice, when it is an originate", () => {
    expect(declineIfBusy(incoming({ originateId: "x", originateTo: "1002" }))).toBe(true);
    expect(invoke).toHaveBeenCalledWith("sip_hangup", { callId: "in1" });
    expect(useAppStore.getState().callHistory).toEqual([]);
    expect(useToastStore.getState().current).toMatchObject({ message: "callFromDevice.busyHere", severity: "error" });
  });

  it("is not declined when nothing is live", () => {
    useAppStore.setState({ activeCalls: [call({ state: "ended" })] });
    expect(declineIfBusy(incoming({ originateId: "x", originateTo: "1002" }))).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
  });
});
