import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../i18n", () => ({ default: { t: (k: string, o?: { device?: string }) => (o?.device ? `${k}:${o.device}` : k) } }));
vi.mock("./appStore", async () => {
  const { create } = await import("zustand");
  return { useAppStore: create(() => ({ activeCalls: [] })) };
});

import { useCallFromDeviceStore } from "./callFromDeviceStore";
import { useToastStore } from "./toastStore";
import { ORIGINATE_LIMIT_MS, ORIGINATE_POLL_MS } from "../utils/callFromDevice";

const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
const device = { registrationId: "r-ios", label: "iPhone" };
const CALL = "22222222-2222-4222-8222-222222222222";
const statusRoute = `GET /tenants/current/calls/${CALL}`;

function pbx(routes: Record<string, unknown | Error | (() => unknown)>) {
  invoke.mockImplementation(async (cmd: string, args?: { method?: string; path?: string }) => {
    if (cmd !== "pbx_me_request") throw new Error(`unexpected ${cmd}`);
    const hit = routes[`${args?.method} ${args?.path}`];
    if (hit === undefined) throw new Error(`unrouted ${args?.method} ${args?.path}`);
    const v = typeof hit === "function" ? (hit as () => unknown)() : hit;
    if (v instanceof Error) throw v;
    return v;
  });
}

const toast = () => useToastStore.getState().current;
const store = () => useCallFromDeviceStore.getState();

describe("callFromDeviceStore", () => {
  beforeEach(() => {
    invoke.mockReset();
    store().dismiss();
    useCallFromDeviceStore.setState({ requesting: false });
    useToastStore.setState({ current: null, queue: [] });
    vi.useFakeTimers();
  });

  afterEach(() => {
    store().dismiss();
    vi.useRealTimers();
  });

  it("posts the destination and the device, and watches the call it is given", async () => {
    pbx({ "POST /me/calls": { call_id: CALL } });
    expect(await store().start(mailbox, device, "+13035550100")).toBe(true);
    expect(invoke).toHaveBeenCalledWith("pbx_me_request", {
      mailbox,
      method: "POST",
      path: "/me/calls",
      body: { destination: "+13035550100", device_id: "r-ios" },
    });
    expect(store().progress).toMatchObject({ callId: CALL, device: "iPhone", status: "pending" });
  });

  it("shows ringing, then says the other device is on the call", async () => {
    let status = "ringing";
    pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: () => ({ status }) });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS);
    expect(store().progress?.status).toBe("ringing");
    status = "connected";
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS);
    expect(store().progress).toBeNull();
    expect(toast()).toMatchObject({ message: "callFromDevice.connected:iPhone", severity: "success" });
  });

  it("says so when the call fails or expires", async () => {
    pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: { status: "expired" } });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS);
    expect(store().progress).toBeNull();
    expect(toast()).toMatchObject({ message: "callFromDevice.notAnswered:iPhone", severity: "error" });
  });

  it("shows the PBX's detail when the call failed, and the plain line when there is none", async () => {
    pbx({
      "POST /me/calls": { call_id: CALL },
      [statusRoute]: { id: CALL, status: "failed", detail: "busy here" },
    });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS);
    expect(toast()).toMatchObject({ message: "callFromDevice.failedDetail:iPhone", severity: "error" });
    useToastStore.setState({ current: null, queue: [] });
    pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: { status: "failed", detail: null } });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS);
    expect(toast()).toMatchObject({ message: "callFromDevice.failed:iPhone", severity: "error" });
  });

  it("gives up after the limit when the PBX never says", async () => {
    pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: { status: "pending" } });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_LIMIT_MS + 10);
    expect(store().progress).toBeNull();
    expect(toast()?.message).toBe("callFromDevice.notAnswered:iPhone");
  });

  it("a status read that fails is not an answer", async () => {
    pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: new Error("down") });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS * 3);
    expect(store().progress?.status).toBe("pending");
    expect(toast()).toBeNull();
  });

  it("says at once when the status is one this app does not know or is missing", async () => {
    for (const body of [{ status: "dialing" }, {}]) {
      pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: body });
      await store().start(mailbox, device, "1002");
      await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS);
      expect(store().progress).toBeNull();
      expect(toast()).toMatchObject({ message: "callFromDevice.statusUnknown:iPhone", severity: "error" });
      useToastStore.setState({ current: null, queue: [] });
    }
  });

  it.each([401, 403, 404])("says at once when reading the status is refused with %i", async (status) => {
    pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: Object.assign(new Error("x"), { status }) });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS);
    expect(store().progress).toBeNull();
    expect(toast()).toMatchObject({ message: "callFromDevice.statusDenied:iPhone", severity: "error" });
  });

  it("keeps waiting through a server error on the status read", async () => {
    pbx({ "POST /me/calls": { call_id: CALL }, [statusRoute]: Object.assign(new Error("x"), { status: 503 }) });
    await store().start(mailbox, device, "1002");
    await vi.advanceTimersByTimeAsync(ORIGINATE_POLL_MS * 2);
    expect(store().progress?.status).toBe("pending");
    expect(toast()).toBeNull();
  });

  it.each([
    [400, "callFromDevice.errMalformed"],
    [403, "callFromDevice.errNoExtension"],
    [404, "callFromDevice.errNotYourDevice"],
    [409, "callFromDevice.errOffline"],
    [422, "callFromDevice.errRules"],
    [429, "callFromDevice.errLimit"],
    [500, "callFromDevice.errGeneric"],
  ])("tells the person what a %i means", async (status, key) => {
    pbx({ "POST /me/calls": Object.assign(new Error("x"), { status }) });
    expect(await store().start(mailbox, device, "911")).toBe(false);
    expect(toast()).toMatchObject({ message: key, severity: "error" });
    expect(store().progress).toBeNull();
    expect(store().requesting).toBe(false);
  });

  it("an answer with no call id is a failure, not a call to watch", async () => {
    pbx({ "POST /me/calls": {} });
    expect(await store().start(mailbox, device, "1002")).toBe(false);
    expect(store().progress).toBeNull();
    expect(toast()?.message).toBe("callFromDevice.errGeneric");
  });

  it("does not post a second request while one is being posted", async () => {
    let release: (v: unknown) => void = () => {};
    invoke.mockImplementation(() => new Promise((r) => (release = r)));
    const first = store().start(mailbox, device, "1002");
    expect(await store().start(mailbox, device, "1003")).toBe(false);
    release({ call_id: CALL });
    await first;
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("starts nothing without a destination", async () => {
    expect(await store().start(mailbox, device, "")).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
  });
});
