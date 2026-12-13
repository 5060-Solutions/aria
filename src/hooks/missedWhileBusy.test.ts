import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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
const notifyText = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../utils/messageNotification", () => ({ notifyText }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));
vi.mock("i18next", () => ({ default: { t: (k: string) => k } }));

import { declineIfBusy, finishCall } from "./useSip";
import { useAppStore } from "../stores/appStore";
import { useCallMoveStore } from "../stores/callMoveStore";
import type { ActiveCall } from "../types/sip";

const ringing = (over: Partial<ActiveCall> = {}): ActiveCall =>
  ({
    id: "c1",
    accountId: "acct",
    remoteUri: "sip:+13035550100@pbx",
    state: "incoming",
    direction: "inbound",
    startTime: Date.now(),
    muted: false,
    held: false,
    recording: false,
    hasEarlyMedia: false,
    sipCallId: "leg-1",
    ...over,
  }) as ActiveCall;

const history = () => useAppStore.getState().callHistory;
const incoming = (callId: string, over: Record<string, unknown> = {}) =>
  ({ callId, accountId: "acct", remoteUri: "sip:+13035550100@pbx", remoteName: null, state: "incoming", direction: "inbound", ...over }) as never;

describe("a ring turned away because another call is live", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(1_000_000_000);
    invoke.mockClear();
    useAppStore.setState({ activeCalls: [], activeCall: null, callHistory: [] } as never);
    useCallMoveStore.setState({ pulling: null, movedTo: null, movedSaid: null });
  });
  afterEach(() => vi.useRealTimers());

  it("is filed as missed while on another call", () => {
    useAppStore.getState().setActiveCall(ringing({ id: "live", state: "connected", connectTime: 1 }));
    expect(declineIfBusy(incoming("in-2"))).toBe(true);
    expect(history()).toHaveLength(1);
    expect(history()[0]).toMatchObject({ id: "in-2", missed: true, missedWhileBusy: true });
    expect(invoke).toHaveBeenCalledWith("sip_hangup", expect.objectContaining({ callId: "in-2" }));
  });

  it("is filed the same way while a Move here pull is in flight", () => {
    useCallMoveStore.setState({ pulling: "pull-1" });
    expect(declineIfBusy(incoming("in-3"))).toBe(true);
    expect(history()[0]).toMatchObject({ id: "in-3", missed: true, missedWhileBusy: true });
  });

  it("a ring the person declines stays a plain missed call", () => {
    useAppStore.getState().setActiveCall(ringing());
    finishCall("c1");
    expect(history()).toHaveLength(1);
    expect(history()[0].missed).toBe(true);
    expect(history()[0].missedWhileBusy).toBeUndefined();
  });

  it("a ring turned away while another call only rings in is a plain missed call", () => {
    // Two callers at once (another account, a hunt group): the person was on
    // no call, so "while on another call" would be untrue.
    useAppStore.getState().setActiveCall(ringing({ id: "first" }));
    expect(declineIfBusy(incoming("in-5", { remoteUri: "sip:+13035550199@pbx", accountId: "other" }))).toBe(true);
    expect(history()[0]).toMatchObject({ id: "in-5", missed: true });
    expect(history()[0].missedWhileBusy).toBeUndefined();
  });

  it("a ring turned away while placing a call is missed while on another call", () => {
    useAppStore.getState().setActiveCall(ringing({ id: "out", state: "ringing", direction: "outbound" }));
    expect(declineIfBusy(incoming("in-6"))).toBe(true);
    expect(history()[0]).toMatchObject({ id: "in-6", missed: true, missedWhileBusy: true });
  });

  it("a ring with no other call live is not turned away", () => {
    expect(declineIfBusy(incoming("in-4"))).toBe(false);
    expect(history()).toHaveLength(0);
  });
});
