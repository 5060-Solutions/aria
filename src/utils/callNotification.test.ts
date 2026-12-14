import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>(async () => undefined));
const granted = vi.hoisted(() => ({ value: true }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(async () => granted.value),
  requestPermission: vi.fn(async () => "denied"),
}));

import {
  dismissCallNotification,
  dismissStoppedRinging,
  notifyRingingCall,
  ringingNotificationsForTest,
} from "./callNotification";

const flush = () => new Promise((r) => setTimeout(r, 0));
const calls = (cmd: string) => invoke.mock.calls.filter(([c]) => c === cmd).map(([, a]) => a);

describe("the notification of a ringing call", () => {
  beforeEach(async () => {
    for (const id of ringingNotificationsForTest()) dismissCallNotification(id);
    await flush();
    invoke.mockClear();
    granted.value = true;
  });

  it("is shown under the call's id", async () => {
    notifyRingingCall("c1", "Coming back", "Ann");
    await flush();
    expect(calls("show_call_notification")).toEqual([{ key: "c1", title: "Coming back", body: "Ann" }]);
  });

  it("is shown once per call", async () => {
    notifyRingingCall("c1", "Coming back", "Ann");
    notifyRingingCall("c1", "Coming back", "Ann");
    await flush();
    expect(calls("show_call_notification")).toHaveLength(1);
  });

  it("is not shown without permission, and then has nothing to remove", async () => {
    granted.value = false;
    notifyRingingCall("c1", "Coming back", "Ann");
    await flush();
    dismissCallNotification("c1");
    await flush();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("is removed once, after it was shown", async () => {
    let shown!: () => void;
    invoke.mockImplementationOnce(() => new Promise((r) => (shown = () => r(undefined))));
    notifyRingingCall("c1", "Coming back", "Ann");
    await flush();
    dismissCallNotification("c1");
    dismissCallNotification("c1");
    await flush();
    // Still being shown: removing it now would leave the toast behind.
    expect(calls("dismiss_call_notification")).toEqual([]);
    shown();
    await flush();
    expect(calls("dismiss_call_notification")).toEqual([{ key: "c1" }]);
  });

  it("is removed when its call no longer rings, and kept while it does", async () => {
    notifyRingingCall("c1", "Coming back", "Ann");
    notifyRingingCall("c2", "Coming back", "Bob");
    await flush();
    dismissStoppedRinging([{ id: "c1", state: "incoming" }, { id: "c2", state: "connected" }]);
    await flush();
    expect(calls("dismiss_call_notification")).toEqual([{ key: "c2" }]);
    dismissStoppedRinging([{ id: "c1", state: "ended" }]);
    await flush();
    expect(calls("dismiss_call_notification")).toEqual([{ key: "c2" }, { key: "c1" }]);
    expect(ringingNotificationsForTest()).toEqual([]);
  });

  it("does nothing for a call that was never notified", async () => {
    dismissCallNotification("nope");
    dismissStoppedRinging([]);
    await flush();
    expect(invoke).not.toHaveBeenCalled();
  });
});
