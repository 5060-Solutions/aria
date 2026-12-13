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
const chirp = vi.hoisted(() => vi.fn());
const t = vi.hoisted(() => (k: string, o?: { device?: string }) => (o?.device ? `${k}:${o.device}` : k));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../audio/handoffChirp", () => ({ playHandoffChirp: chirp }));
vi.mock("../i18n", () => ({ default: { t } }));
vi.mock("i18next", () => ({ default: { t } }));

import { MOVED_LABEL_WAIT_MS, declineIfBusy, finishCall, pullCallEvent } from "./useSip";
import { useAppStore } from "../stores/appStore";
import { useToastStore } from "../stores/toastStore";
import { useCallMoveStore } from "../stores/callMoveStore";
import { parseActiveCalls } from "../utils/callMove";
import type { ActiveCall } from "../types/sip";

const live = (over: Partial<ActiveCall> = {}): ActiveCall =>
  ({
    id: "c1",
    accountId: "acct",
    remoteUri: "sip:+13035550100@x",
    state: "connected",
    direction: "inbound",
    startTime: 0,
    connectTime: 1,
    muted: false,
    held: false,
    recording: false,
    hasEarlyMedia: false,
    sipCallId: "leg-1",
    ...over,
  }) as ActiveCall;

const toasts = () => {
  const s = useToastStore.getState();
  return [s.current, ...s.queue].flatMap((x) => (x ? [x.message] : []));
};
const shown = (id = "c1") => useAppStore.getState().activeCalls.find((c) => c.id === id);

const wire = {
  id: "11111111-1111-4111-8111-111111111111",
  state: "active",
  direction: "outbound",
  remote: { number: "+13035550100", name: "Ann" },
  started_at: "2026-11-25T22:00:00Z",
  device: { registration_id: "r-ios", label: "Aria iOS" },
  sip_call_id: "leg-9",
};

describe("the end of a call that moved away", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    chirp.mockReset();
    useToastStore.setState({ current: null, queue: [] });
    useCallMoveStore.setState({ accountId: "acct", calls: [], devices: [], current: "r-mac", movedTo: null, movedSaid: null });
    useAppStore.getState().setActiveCall(live());
  });
  afterEach(() => vi.useRealTimers());

  it("says Moved to another device, not Call ended, for a BYE marked moved, with the cue", () => {
    finishCall("c1", { sipCallId: "leg-1", reason: "moved" });
    expect(shown()?.state).toBe("ended");
    expect(shown()?.movedTo).toBe("callMove.anotherDevice");
    expect(chirp).toHaveBeenCalledOnce();
    vi.advanceTimersByTime(MOVED_LABEL_WAIT_MS);
    expect(toasts()).toEqual(["callMove.movedTo:callMove.anotherDevice"]);
  });

  it("names the device the call_moved event named", () => {
    useCallMoveStore.setState({ movedTo: { label: "Aria iOS", at: Date.now(), sipCallId: "leg-1" } });
    finishCall("c1", { sipCallId: "leg-1", reason: "moved" });
    expect(shown()?.movedTo).toBe("Aria iOS");
    expect(toasts()).toEqual(["callMove.movedTo:Aria iOS"]);
    expect(chirp).toHaveBeenCalledOnce();
  });

  it("says it once, with the device's name, when the call_moved event follows the BYE", () => {
    const [call] = parseActiveCalls([{ ...wire, sip_call_id: "leg-1" }]);
    useCallMoveStore.setState({ calls: [call], devices: [{ registrationId: "r-ios", label: "Aria iOS", online: true }] });
    finishCall("c1", { sipCallId: "leg-1", reason: "moved" });
    useCallMoveStore.getState().applyEvent({ type: "call_moved", callId: call.id, fromRegistrationId: "r-mac", toRegistrationId: "r-ios" }, null);
    vi.advanceTimersByTime(MOVED_LABEL_WAIT_MS);
    expect(toasts()).toEqual(["callMove.movedTo:Aria iOS"]);
    expect(shown()?.movedTo).toBe("Aria iOS");
    expect(chirp).toHaveBeenCalledOnce();
  });

  it("a later move of another call is still told", () => {
    const [first] = parseActiveCalls([{ ...wire, sip_call_id: "leg-1" }]);
    const [second] = parseActiveCalls([{ ...wire, id: "22222222-2222-4222-8222-222222222222", sip_call_id: "" }]);
    useCallMoveStore.setState({
      calls: [first, second],
      devices: [
        { registrationId: "r-ios", label: "Aria iOS", online: true },
        { registrationId: "r-pix", label: "Pixel 9", online: true },
      ],
    });
    finishCall("c1", { sipCallId: "leg-1", reason: "moved" });
    useCallMoveStore.getState().applyEvent({ type: "call_moved", callId: first.id, fromRegistrationId: "r-mac", toRegistrationId: "r-ios" }, null);
    vi.advanceTimersByTime(MOVED_LABEL_WAIT_MS);
    useCallMoveStore.getState().applyEvent({ type: "call_moved", callId: second.id, fromRegistrationId: "r-mac", toRegistrationId: "r-pix" }, null);
    expect(toasts()).toEqual(["callMove.movedTo:Aria iOS", "callMove.movedTo:Pixel 9"]);
    expect(chirp).toHaveBeenCalledTimes(2);
  });

  it("an ordinary end says nothing about moving and plays no cue", () => {
    finishCall("c1", { sipCallId: "leg-1" });
    expect(shown()?.state).toBe("ended");
    expect(shown()?.movedTo).toBeUndefined();
    expect(toasts()).toEqual([]);
    expect(chirp).not.toHaveBeenCalled();
  });
});

describe("the call a pull brings here", () => {
  beforeEach(() => {
    chirp.mockReset();
    useAppStore.setState({ activeCalls: [], activeCall: null } as never);
    useCallMoveStore.setState({ accountId: "acct", calls: [], pulling: null, pending: null, requesting: false });
  });

  it("shows the original party, not *11, and files it under them", async () => {
    const [call] = parseActiveCalls([wire]);
    let localId = "";
    invoke.mockImplementation(async (cmd, args) => {
      if (cmd === "sip_pull_call") localId = (args as { callId: string }).callId;
      return undefined;
    });
    const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
    const run = useCallMoveStore.getState().moveHere(mailbox, call);
    await new Promise((r) => setTimeout(r, 0));
    const payload = { accountId: "acct", callId: localId, remoteUri: "sip:*11@pbx.example", remoteName: null, direction: "outbound" };

    // Its dialing is not shown: the banner says "Moving call...".
    expect(pullCallEvent({ ...payload, state: "dialing" } as never)).toBe(true);
    expect(shown(localId)).toBeUndefined();

    expect(pullCallEvent({ ...payload, state: "connected", sipCallId: "pull-leg" } as never)).toBe(true);
    const c = shown(localId);
    expect(c).toMatchObject({ remoteUri: "sip:+13035550100@pbx.example", remoteName: "Ann", direction: "outbound", state: "connected", pulled: true });
    expect(c?.connectTime).toBe(Date.parse("2026-11-25T22:00:00Z"));
    expect(await run).toBe(true);
    expect(chirp).toHaveBeenCalledOnce();

    // Later events are the call's own.
    expect(pullCallEvent({ ...payload, state: "ended" } as never)).toBe(false);
    finishCall(localId, { remoteUri: "sip:*11@pbx.example", sipCallId: "pull-leg" });
    const filed = useAppStore.getState().callHistory.find((h) => h.id === localId);
    expect(filed?.remoteUri).toBe("sip:+13035550100@pbx.example");
    expect(filed?.remoteName).toBe("Ann");
  });

  it("a pull whose audio never connected says the call stayed on the old device, and is not filed", async () => {
    const [call] = parseActiveCalls([wire]);
    let localId = "";
    invoke.mockImplementation(async (cmd, args) => {
      if (cmd === "sip_pull_call") localId = (args as { callId: string }).callId;
      return undefined;
    });
    useToastStore.setState({ current: null, queue: [] });
    const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
    const run = useCallMoveStore.getState().moveHere(mailbox, call);
    await new Promise((r) => setTimeout(r, 0));
    const payload = { accountId: "acct", callId: localId, remoteUri: "sip:*11@pbx.example", remoteName: null, direction: "outbound" };
    pullCallEvent({ ...payload, state: "connected", sipCallId: "pull-leg" } as never);
    await run;
    expect(shown(localId)?.moveFrom).toBe("Aria iOS");
    const before = useAppStore.getState().callHistory.length;
    finishCall(localId, { sipCallId: "pull-leg", reason: "no_media" });
    expect(toasts()).toEqual(["callMove.stayedOn:Aria iOS"]);
    expect(toasts()).not.toContain("call.ended");
    expect(shown(localId)?.movedTo).toBeUndefined();
    expect(useAppStore.getState().callHistory.length).toBe(before);
    expect(chirp).toHaveBeenCalledOnce();
  });

  it("a moved-in call whose audio never connected names the other device when it is not known", () => {
    useToastStore.setState({ current: null, queue: [] });
    useAppStore.getState().setActiveCall(live({ id: "m1", moveId: "m-1" }));
    finishCall("m1", { reason: "no_media" });
    expect(toasts()).toEqual(["callMove.stayedElsewhere"]);
    expect(chirp).not.toHaveBeenCalled();
  });

  it("an incoming call while a pull is in flight is declined, the fallback's move is not", () => {
    useCallMoveStore.setState({ pulling: "11111111-1111-4111-8111-111111111111" });
    const p = { accountId: "acct", callId: "in-1", state: "incoming", remoteUri: "sip:1002@x", remoteName: null, direction: "inbound" };
    expect(declineIfBusy(p as never)).toBe(true);
    expect(declineIfBusy({ ...p, callId: "in-2", moveId: "M-1", moveAutoAnswer: true } as never)).toBe(false);
  });

  it("a call coming back after a failed move rings while a pull is in flight", () => {
    useCallMoveStore.setState({ pulling: "11111111-1111-4111-8111-111111111111" });
    const p = { accountId: "acct", callId: "ret-1", state: "incoming", remoteUri: "sip:1002@x", remoteName: null, direction: "inbound", returning: true };
    expect(declineIfBusy(p as never)).toBe(false);
  });

  it("a refused pull shows no call at all", async () => {
    const [call] = parseActiveCalls([wire]);
    let localId = "";
    invoke.mockImplementation(async (cmd, args) => {
      if (cmd === "sip_pull_call") localId = (args as { callId: string }).callId;
      return undefined;
    });
    const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
    const run = useCallMoveStore.getState().moveHere(mailbox, call);
    await new Promise((r) => setTimeout(r, 0));
    pullCallEvent({ accountId: "acct", callId: localId, state: "ended", sipStatus: 488, remoteUri: "sip:*11@x", remoteName: null, direction: "outbound" } as never);
    expect(await run).toBe(false);
    expect(shown(localId)).toBeUndefined();
    expect(chirp).not.toHaveBeenCalled();
  });
});
