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

import { syncBleScanning } from "./useCallMove";

const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };

describe("Bluetooth scanning follows the opt-in", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  it("scans when the person has opted in and there is an account", async () => {
    await syncBleScanning(mailbox, true, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_scanning", { on: true });
  });

  it("does not scan without the opt-in", async () => {
    await syncBleScanning(mailbox, false, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_scanning", { on: false });
  });

  it("is off when there is no mailbox, even with the opt-in", async () => {
    await syncBleScanning(null, true, true);
    expect(invoke).toHaveBeenCalledWith("ble_set_scanning", { on: false });
  });

  it("does nothing when this computer cannot scan", async () => {
    await syncBleScanning(mailbox, true, false);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("a failed change is logged and not thrown", async () => {
    invoke.mockRejectedValueOnce(new Error("no adapter"));
    await expect(syncBleScanning(mailbox, true, true)).resolves.toBeUndefined();
  });
});
