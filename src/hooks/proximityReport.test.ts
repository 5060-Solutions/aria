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

import { reportProximity } from "./useCallMove";
import type { BleSeen } from "../utils/callMove";

const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
const SEEN: BleSeen = { token: "cd".repeat(12), age_secs: 4, rssi: -60 };
const URN = "urn:uuid:6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10";

/** Answers the desktop commands a report makes, and records the PBX request. */
function desktop(hash: string | null, heard: BleSeen[] | Error, rejectPost = false) {
  const posted: unknown[] = [];
  invoke.mockImplementation(async (cmd: string, args?: { body?: unknown; path?: string }) => {
    if (cmd === "network_fingerprint") return hash;
    if (cmd === "ble_sightings") {
      if (heard instanceof Error) throw heard;
      return heard;
    }
    if (cmd === "sip_instance_urn") return URN;
    if (cmd === "ble_mark_reported") return undefined;
    if (cmd === "pbx_me_request") {
      posted.push(args);
      if (rejectPost) throw new Error("PBX unreachable");
      return null;
    }
    throw new Error(`unexpected ${cmd}`);
  });
  return posted;
}

describe("reporting proximity", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("sends the network hash and the Bluetooth tokens heard", async () => {
    const posted = desktop("ab".repeat(32), [SEEN]);
    await reportProximity(mailbox);
    expect(posted).toEqual([
      expect.objectContaining({
        method: "POST",
        path: `/me/devices/current/proximity?sip_instance=${encodeURIComponent(URN)}`,
        body: { network_hash: "ab".repeat(32), ble_seen: [SEEN] },
      }),
    ]);
  });

  it("reports tokens heard even with no network hash", async () => {
    const posted = desktop(null, [SEEN]);
    await reportProximity(mailbox);
    expect(posted).toHaveLength(1);
    expect(posted[0]).toMatchObject({ body: { ble_seen: [SEEN] } });
  });

  it("does not report when there is nothing to say", async () => {
    const posted = desktop(null, []);
    await reportProximity(mailbox);
    expect(posted).toEqual([]);
  });

  it("still reports the network when the Bluetooth read fails", async () => {
    const posted = desktop("ab".repeat(32), new Error("no scanner"));
    await reportProximity(mailbox);
    expect(posted).toHaveLength(1);
    expect(posted[0]).toEqual(expect.objectContaining({ body: { network_hash: "ab".repeat(32) } }));
  });
});

describe("the ten second gap on reports with tokens", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  const marked = () => invoke.mock.calls.filter(([cmd]) => cmd === "ble_mark_reported").length;

  it("is used up only after the PBX took the report", async () => {
    desktop("ab".repeat(32), [SEEN]);
    await reportProximity(mailbox);
    expect(marked()).toBe(1);
  });

  it("is left alone when the post fails, so the same tokens are offered again", async () => {
    desktop("ab".repeat(32), [SEEN], true);
    await expect(reportProximity(mailbox)).rejects.toThrow("PBX unreachable");
    expect(marked()).toBe(0);
  });

  it("is left alone by a report that carried no tokens", async () => {
    desktop("ab".repeat(32), []);
    await reportProximity(mailbox);
    expect(marked()).toBe(0);
  });
});
