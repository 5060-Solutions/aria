import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));
vi.mock("../stores/appStore", async () => {
  const { create } = await import("zustand");
  return { useAppStore: create(() => ({ accounts: [], activeAccountId: null, activeCalls: [] })) };
});

import { syncBle } from "./useCallMove";
import { useCallMoveStore } from "../stores/callMoveStore";

const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };

describe("Bluetooth scanning and advertising follow the opt-in", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  it("scans and advertises when the person has opted in and there is an account", async () => {
    await syncBle(mailbox, true, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_scanning", { on: true });
    expect(invoke).toHaveBeenCalledWith("ble_set_advertising", { on: true, mailbox });
  });

  it("registers the account the backend reports for, on its own timer", async () => {
    await syncBle(mailbox, true, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_reporting", { on: true, mailbox });
    await syncBle(mailbox, false, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_reporting", { on: false, mailbox: null });
  });

  it("shows what the OS refused, from the status the backend keeps", async () => {
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "ble_set_scanning") throw new Error("Bluetooth is not usable: denied");
      if (cmd === "ble_status") return { scanProblem: "permission", advertisingProblem: null, optedOut: false };
      return undefined;
    });
    await syncBle(mailbox, true, true);
    expect(useCallMoveStore.getState().bleStatus.scanProblem).toBe("permission");
  });

  it("does neither without the opt-in, and hands over no account", async () => {
    await syncBle(mailbox, false, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_scanning", { on: false });
    expect(invoke).toHaveBeenCalledWith("ble_set_advertising", { on: false, mailbox: null });
  });

  it("is off when there is no mailbox, even with the opt-in", async () => {
    await syncBle(null, true, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_scanning", { on: false });
    expect(invoke).toHaveBeenCalledWith("ble_set_advertising", { on: false, mailbox: null });
  });

  it("does nothing when this computer cannot do Bluetooth", async () => {
    await syncBle(mailbox, true, false);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("a failed change is logged and not thrown, and one failing does not stop the other", async () => {
    invoke.mockRejectedValueOnce(new Error("permission refused"));
    await expect(syncBle(mailbox, true, true)).resolves.toBeUndefined();
    expect(invoke).toHaveBeenCalledWith("ble_set_advertising", { on: true, mailbox });
  });
});
