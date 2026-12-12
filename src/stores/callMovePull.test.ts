import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
const chirp = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../audio/handoffChirp", () => ({ playHandoffChirp: chirp }));
vi.mock("../i18n", () => ({ default: { t: (k: string, o?: { device?: string }) => (o?.device ? `${k}:${o.device}` : k) } }));
vi.mock("./appStore", async () => {
  const { create } = await import("zustand");
  return { useAppStore: create(() => ({ activeCalls: [] as { id: string; state: string }[] })) };
});

import { useCallMoveStore } from "./callMoveStore";
import { useToastStore } from "./toastStore";
import { parseActiveCalls } from "../utils/callMove";

const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
const CALL = "11111111-1111-4111-8111-111111111111";
const wire = {
  id: CALL,
  state: "active",
  direction: "inbound",
  remote: { number: "+13035550100", name: "Ann" },
  started_at: "2026-11-25T22:00:00Z",
  device: { registration_id: "r-ios", label: "Aria iOS", user_agent: "", transport: "tls" },
  sip_call_id: "leg-1",
};
const [call] = parseActiveCalls([wire]);
const store = () => useCallMoveStore.getState();
const msg = () => useToastStore.getState().current?.message;

/**
 * The backend and the PBX, mocked. Each pull ends as the next entry of
 * `pulls` says: "connected", or the SIP status that refused it. The ended or
 * connected event arrives a moment after the command returns, as it does.
 */
function backend(pulls: ("connected" | number)[], routes: Record<string, unknown> = {}) {
  const placed: { callId: string; pullId: string; accountId: string }[] = [];
  invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === "sip_pull_call") {
      const a = args as { callId: string; pullId: string; accountId: string };
      placed.push(a);
      const next = pulls.shift();
      setTimeout(() => {
        if (next === "connected") store().pullEvent(a.callId, "connected");
        else store().pullEvent(a.callId, "ended", next);
      }, 0);
      return a.callId;
    }
    if (cmd === "sip_instance_urn") return "urn:uuid:abc";
    if (cmd.startsWith("callmove_") || cmd === "sip_hangup") return undefined;
    if (cmd !== "pbx_me_request") throw new Error(`unexpected ${cmd}`);
    const key = `${args?.method} ${args?.path}`;
    if (!(key in routes)) throw new Error(`unrouted ${key}`);
    return routes[key];
  });
  return placed;
}
const posts = () =>
  invoke.mock.calls.filter(([c, a]) => c === "pbx_me_request" && (a as { method: string }).method === "POST");

describe("Move here by pull", () => {
  beforeEach(() => {
    invoke.mockReset();
    chirp.mockReset();
    useCallMoveStore.setState({ accountId: "acct", calls: [call], devices: [], current: null, currentAt: 0, requesting: false, pending: null, movedTo: null, movedSaid: null, pulling: null });
    useToastStore.setState({ current: null, queue: [] });
  });

  afterEach(() => {
    store().clearPending();
    vi.useRealTimers();
  });

  it("pulls the call with X-Aria-Pull and is done when the PBX answers, with the cue", async () => {
    const placed = backend(["connected"]);
    const run = store().moveHere(mailbox, call);
    expect(store().pulling).toBe(CALL);
    expect(await run).toBe(true);
    expect(placed).toHaveLength(1);
    expect(placed[0]).toMatchObject({ accountId: "acct", pullId: CALL });
    expect(placed[0].callId).toMatch(/^[0-9a-f-]{36}$/);
    expect(posts()).toHaveLength(0);
    expect(chirp).toHaveBeenCalledOnce();
    expect(store().pulling).toBeNull();
    expect(msg()).toBeUndefined();
  });

  it("falls back to the API move on 404 while the call is still listed", async () => {
    const placed = backend([404], {
      "GET /me/calls/active": [wire],
      "GET /me/devices/current?sip_instance=urn%3Auuid%3Aabc": { registration_id: "r-mac" },
      [`POST /me/calls/${CALL}/move`]: { move_id: "M-1" },
    });
    expect(await store().moveHere(mailbox, call)).toBe(true);
    expect(placed).toHaveLength(1);
    expect(invoke).toHaveBeenCalledWith("pbx_me_request", {
      mailbox,
      method: "POST",
      path: `/me/calls/${CALL}/move`,
      body: { to_registration_id: "r-mac" },
    });
    // The fallback's move is pending, so the banner still says "Moving call...".
    expect(store().pending?.moveId).toBe("m-1");
    expect(chirp).not.toHaveBeenCalled();
  });

  it("does not fall back on 404 for a call no longer listed", async () => {
    backend([404], { "GET /me/calls/active": [] });
    expect(await store().moveHere(mailbox, call)).toBe(false);
    expect(posts()).toHaveLength(0);
    expect(msg()).toBe("callMove.errNotFound");
  });

  it("retries a 491 once after about a second", async () => {
    vi.useFakeTimers();
    const placed = backend([491, "connected"]);
    const run = store().moveHere(mailbox, call);
    await vi.advanceTimersByTimeAsync(500);
    expect(placed).toHaveLength(1);
    expect(store().pulling).toBe(CALL);
    await vi.advanceTimersByTimeAsync(600);
    expect(placed).toHaveLength(2);
    expect(placed[0].callId).not.toBe(placed[1].callId);
    expect(await run).toBe(true);
    expect(chirp).toHaveBeenCalledOnce();
  });

  it("explains a second 491", async () => {
    vi.useFakeTimers();
    const placed = backend([491, 491]);
    const run = store().moveHere(mailbox, call);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(await run).toBe(false);
    expect(placed).toHaveLength(2);
    expect(posts()).toHaveLength(0);
    expect(msg()).toBe("callMove.errPullBusy");
    expect(chirp).not.toHaveBeenCalled();
  });

  it.each([
    [488, "callMove.errPullMedia"],
    [403, "callMove.errPullForbidden"],
    [400, "callMove.errNotFound"],
    [500, "callMove.errGeneric"],
  ])("explains a %i", async (status, key) => {
    backend([status]);
    expect(await store().moveHere(mailbox, call)).toBe(false);
    expect(msg()).toBe(key);
    expect(posts()).toHaveLength(0);
  });

  it("gives up waiting on a pull the PBX never answers, without a CANCEL that could cross its 200", async () => {
    vi.useFakeTimers();
    let localId = "";
    invoke.mockImplementation(async (cmd: string, args?: { callId: string }) => {
      if (cmd === "sip_pull_call" && args) localId = args.callId;
      return args?.callId;
    });
    const run = store().moveHere(mailbox, call);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(await run).toBe(false);
    expect(invoke).not.toHaveBeenCalledWith("sip_hangup", expect.anything());
    expect(msg()).toBe("callMove.errGeneric");
    // A late answer is still the pulled call, with the cue.
    expect(store().pullFor(localId)).toBe(call);
    store().pullEvent(localId, "connected");
    expect(chirp).toHaveBeenCalledOnce();
    expect(store().pullFor(localId)).toBeNull();
  });

  it("times out a pull whose command never returns", async () => {
    vi.useFakeTimers();
    invoke.mockImplementation(async (cmd: string) => (cmd === "sip_pull_call" ? new Promise(() => {}) : undefined));
    const run = store().moveHere(mailbox, call);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(await run).toBe(false);
    expect(store().pulling).toBeNull();
  });

  it("does not retry a 491 for an account the app has left", async () => {
    vi.useFakeTimers();
    const placed = backend([491, "connected"]);
    const run = store().moveHere(mailbox, call);
    await vi.advanceTimersByTimeAsync(10);
    useCallMoveStore.setState({ accountId: "other" });
    await vi.advanceTimersByTimeAsync(1_500);
    expect(await run).toBe(false);
    expect(placed).toHaveLength(1);
  });

  it("a failed fallback after a 404 is explained by the API move", async () => {
    backend([404], {
      "GET /me/calls/active": [wire],
      "GET /me/devices/current?sip_instance=urn%3Auuid%3Aabc": { registration_id: "r-mac" },
      [`POST /me/calls/${CALL}/move`]: Object.assign(new Error("x"), { status: 409 }),
    });
    invoke.mockImplementation(
      ((base) => async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === "pbx_me_request" && (args as { method: string }).method === "POST") throw Object.assign(new Error("x"), { status: 409 });
        return base(cmd, args);
      })(invoke.getMockImplementation() as (cmd: string, args?: Record<string, unknown>) => Promise<unknown>),
    );
    expect(await store().moveHere(mailbox, call)).toBe(false);
    expect(msg()).toBe("callMove.errBusy");
    expect(store().pulling).toBeNull();
  });

  it("a pull that cannot be placed is explained", async () => {
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "sip_pull_call") throw "Not registered";
      return undefined;
    });
    expect(await store().moveHere(mailbox, call)).toBe(false);
    expect(msg()).toBe("callMove.errGeneric");
    expect(store().pulling).toBeNull();
  });

  it("only routes the pull's own call to it", async () => {
    let localId = "";
    invoke.mockImplementation(async (cmd: string, args?: { callId: string }) => {
      if (cmd === "sip_pull_call" && args) localId = args.callId;
      return args?.callId;
    });
    const run = store().moveHere(mailbox, call);
    await new Promise((r) => setTimeout(r, 0));
    expect(store().pullFor("someone-else")).toBeNull();
    expect(store().pullFor(localId)).toBe(call);
    store().pullEvent(localId, "dialing");
    expect(store().pullFor(localId)).toBe(call);
    store().pullEvent(localId, "connected");
    expect(store().pullFor(localId)).toBeNull();
    expect(await run).toBe(true);
  });

  it("one Move here at a time", async () => {
    backend(["connected"]);
    const first = store().moveHere(mailbox, call);
    expect(await store().moveHere(mailbox, call)).toBe(false);
    expect(await first).toBe(true);
  });
});
