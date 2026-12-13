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

import { ANSWERED_ELSEWHERE_REASON, ROUND_ENDED_REASON, declineIfBusy, finishCall } from "./useSip";
import { useAppStore } from "../stores/appStore";
import { useCallMoveStore } from "../stores/callMoveStore";
import { RETURNING_MISS_WINDOW_MS } from "../utils/returningCall";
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
const shown = (id = "c1") => useAppStore.getState().activeCalls.find((c) => c.id === id);

describe("a ringing call the PBX cancels", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(1_000_000_000);
    useAppStore.setState({ activeCalls: [], activeCall: null, callHistory: [] } as never);
    useCallMoveStore.setState({ pulling: null, movedTo: null, movedSaid: null });
  });
  afterEach(() => vi.useRealTimers());

  it("answered elsewhere is filed as answered elsewhere, not missed, and goes at once", () => {
    useAppStore.getState().setActiveCall(ringing());
    finishCall("c1", { reason: ANSWERED_ELSEWHERE_REASON });
    expect(history()).toHaveLength(1);
    expect(history()[0]).toMatchObject({ id: "c1", missed: false, answeredElsewhere: true });
    expect(shown()).toBeUndefined();
  });

  it("with no reason is still a missed call, shown as ended for a moment", () => {
    useAppStore.getState().setActiveCall(ringing());
    finishCall("c1", {});
    expect(history()[0]).toMatchObject({ id: "c1", missed: true });
    expect(history()[0].answeredElsewhere).toBeUndefined();
    expect(shown()?.state).toBe("ended");
  });

  it("answered elsewhere after this device connected changes nothing", () => {
    useAppStore.getState().setActiveCall(ringing({ state: "connected", connectTime: Date.now() }));
    finishCall("c1", { reason: ANSWERED_ELSEWHERE_REASON });
    expect(history()[0]).toMatchObject({ missed: false });
    expect(history()[0].answeredElsewhere).toBeUndefined();
  });

  it("a returning call is filed missed once for its rounds, not once per round", () => {
    useAppStore.getState().setActiveCall(ringing({ returning: true }));
    finishCall("c1", { reason: ROUND_ENDED_REASON });
    expect(history()).toHaveLength(1);
    expect(history()[0]).toMatchObject({ missed: true, returning: true });
    expect(shown()).toBeUndefined();

    vi.advanceTimersByTime(30_000);
    useAppStore.getState().setActiveCall(ringing({ id: "c2", sipCallId: "leg-2", returning: true }));
    finishCall("c2", { reason: ROUND_ENDED_REASON });
    expect(history().map((e) => e.id)).toEqual(["c1"]);
    expect(shown("c2")).toBeUndefined();
  });

  it("a returning round past the window is filed again", () => {
    useAppStore.getState().setActiveCall(ringing({ returning: true }));
    finishCall("c1", { reason: ROUND_ENDED_REASON });
    vi.advanceTimersByTime(RETURNING_MISS_WINDOW_MS + 1);
    useAppStore.getState().setActiveCall(ringing({ id: "c2", startTime: Date.now(), returning: true }));
    finishCall("c2", { reason: ROUND_ENDED_REASON });
    expect(history().map((e) => e.id)).toEqual(["c2", "c1"]);
  });

  it("a returning call from someone else is filed on its own", () => {
    useAppStore.getState().setActiveCall(ringing({ returning: true }));
    finishCall("c1", { reason: ROUND_ENDED_REASON });
    useAppStore.getState().setActiveCall(ringing({ id: "c2", remoteUri: "sip:1002@pbx", returning: true }));
    finishCall("c2", { reason: ROUND_ENDED_REASON });
    expect(history().map((e) => e.id)).toEqual(["c2", "c1"]);
  });

  it("a returning round answered elsewhere is not missed", () => {
    useAppStore.getState().setActiveCall(ringing({ returning: true }));
    finishCall("c1", { reason: ANSWERED_ELSEWHERE_REASON });
    expect(history()[0]).toMatchObject({ missed: false, answeredElsewhere: true });
  });

  it("an ordinary call with a round-ended cause is still missed, and shown ended", () => {
    useAppStore.getState().setActiveCall(ringing());
    finishCall("c1", { reason: ROUND_ENDED_REASON });
    expect(shown()?.state).toBe("ended");
    useAppStore.getState().setActiveCall(ringing({ id: "c2" }));
    finishCall("c2", { reason: ROUND_ENDED_REASON });
    expect(history().map((e) => e.missed)).toEqual([true, true]);
  });

  it("quietly removing a ringing call leaves the held call in charge", () => {
    useAppStore.getState().setActiveCall(ringing({ id: "held", state: "held", connectTime: 1, held: true }));
    useAppStore.getState().setActiveCall(ringing());
    finishCall("c1", { reason: ANSWERED_ELSEWHERE_REASON });
    expect(shown()).toBeUndefined();
    expect(useAppStore.getState().activeCalls.map((c) => c.id)).toEqual(["held"]);
    expect(useAppStore.getState().activeCall?.id).toBe("held");
  });

  it("a round after one declined while busy is not filed again", () => {
    useAppStore.getState().setActiveCall(ringing({ id: "live", state: "connected", connectTime: 1 }));
    const p = { callId: "r1", accountId: "acct", remoteUri: "sip:+13035550100@pbx", remoteName: null, state: "incoming", direction: "inbound", returning: true } as never;
    expect(declineIfBusy(p)).toBe(true);
    useAppStore.getState().removeCall("live");
    vi.advanceTimersByTime(30_000);
    useAppStore.getState().setActiveCall(ringing({ id: "c2", returning: true }));
    finishCall("c2", { reason: ROUND_ENDED_REASON });
    expect(history().map((e) => e.id)).toEqual(["r1"]);
  });

  it("returning rounds declined while busy are filed once", () => {
    useAppStore.getState().setActiveCall(ringing({ id: "live", state: "connected", connectTime: 1 }));
    const p = (callId: string) =>
      ({ callId, accountId: "acct", remoteUri: "sip:+13035550100@pbx", remoteName: null, state: "incoming", direction: "inbound", returning: true }) as never;
    expect(declineIfBusy(p("r1"))).toBe(true);
    vi.advanceTimersByTime(30_000);
    expect(declineIfBusy(p("r2"))).toBe(true);
    expect(history().map((e) => e.id)).toEqual(["r1"]);
    expect(history()[0]).toMatchObject({ missed: true, returning: true });
  });
});
