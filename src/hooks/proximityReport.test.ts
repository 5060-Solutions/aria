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

import { reportProximity, reportSightings } from "./useCallMove";
import type { BleSeen } from "../utils/callMove";

const mailbox = { accountId: "acct", apiUrl: "https://api.example.com", extension: "1001", domain: "t.example" };
const SEEN: BleSeen = { token: "cd".repeat(12), age_secs: 4, rssi: -60 };
const URN = "urn:uuid:6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10";

/** Answers the desktop commands a report makes, and records the PBX request. */
function desktop(hash: string | null, heard: BleSeen[] | Error) {
  const posted: unknown[] = [];
  invoke.mockImplementation(async (cmd: string, args?: { body?: unknown; path?: string }) => {
    if (cmd === "network_fingerprint") return hash;
    if (cmd === "ble_sightings") {
      if (heard instanceof Error) throw heard;
      return heard;
    }
    if (cmd === "sip_instance_urn") return URN;
    if (cmd === "pbx_me_request") {
      posted.push(args);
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

describe("reporting only the Bluetooth sightings", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("sends the tokens due, with their age, and no network hash", async () => {
    const posted = desktop("ab".repeat(32), [SEEN]);
    await reportSightings(mailbox);
    expect(posted).toHaveLength(1);
    expect(posted[0]).toMatchObject({ body: { ble_seen: [SEEN] } });
    expect(posted[0]).not.toMatchObject({ body: { network_hash: expect.anything() } });
  });

  it("sends nothing when none are due", async () => {
    const posted = desktop("ab".repeat(32), []);
    await reportSightings(mailbox);
    expect(posted).toEqual([]);
  });

  it("sends nothing when the read fails", async () => {
    const posted = desktop("ab".repeat(32), new Error("no scanner"));
    await reportSightings(mailbox);
    expect(posted).toEqual([]);
  });
});
