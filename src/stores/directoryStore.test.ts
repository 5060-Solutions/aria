import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Mailbox } from "../utils/voicemail";
import type { DirectoryPerson, DirectoryReply } from "../utils/directory";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("../utils/pbxBinding", () => ({ ensureBound: vi.fn(async () => {}) }));
vi.mock("../utils/log", () => ({ log: { warn: vi.fn(), error: vi.fn(), info: vi.fn() } }));

import { photoKey, useDirectoryStore } from "./directoryStore";

const mailbox: Mailbox = { accountId: "a1", apiUrl: "https://pbx.example", extension: "1001", domain: "t.example" };

const alice: DirectoryPerson = {
  extension_id: "e1",
  number: "1001",
  display_name: "Alice Smith",
  title: null,
  department: null,
  photo: { url: "/api/v1/me/directory/photos/e1", etag: "p1" },
  numbers: [],
  kind: "person",
};

function ready(version: string, people: DirectoryPerson[] = [alice]): DirectoryReply {
  return { supported: true, version, people };
}

/** Answers per command; a function is called with the args. */
function backend(answers: Record<string, unknown>) {
  invoke.mockImplementation(async (cmd: string, args: unknown) => {
    const a = answers[cmd];
    if (a instanceof Error) throw a;
    return typeof a === "function" ? (a as (x: unknown) => unknown)(args) : a;
  });
}

describe("directory store", () => {
  beforeEach(() => {
    invoke.mockReset();
    useDirectoryStore.setState({ byAccount: {}, photos: {} });
    vi.stubGlobal("URL", { ...URL, createObjectURL: vi.fn(() => "blob:photo"), revokeObjectURL: vi.fn() });
  });

  it("shows the cached copy, then what the PBX answers", async () => {
    backend({ directory_cached: ready("v1"), directory_refresh: ready("v2", [alice, { ...alice, extension_id: "e2", number: "1002" }]) });
    await useDirectoryStore.getState().load(mailbox);
    const entry = useDirectoryStore.getState().byAccount.a1;
    expect(entry.status).toBe("ready");
    expect(entry.version).toBe("v2");
    expect(entry.people).toHaveLength(2);
  });

  it("is unsupported, with nothing listed, on a PBX without the route", async () => {
    backend({ directory_cached: null, directory_refresh: { supported: false, version: "", people: [] } });
    await useDirectoryStore.getState().load(mailbox);
    expect(useDirectoryStore.getState().byAccount.a1).toEqual({ status: "unsupported", version: "", people: [] });
  });

  it("is a quiet error when never loaded and the PBX cannot be reached", async () => {
    backend({ directory_cached: null, directory_refresh: new Error("network") });
    await useDirectoryStore.getState().load(mailbox);
    expect(useDirectoryStore.getState().byAccount.a1.status).toBe("error");
  });

  it("keeps what it shows when a later refresh fails", async () => {
    backend({ directory_cached: null, directory_refresh: ready("v1") });
    await useDirectoryStore.getState().load(mailbox);
    backend({ directory_refresh: new Error("network") });
    await useDirectoryStore.getState().refresh(mailbox);
    const entry = useDirectoryStore.getState().byAccount.a1;
    expect(entry.status).toBe("ready");
    expect(entry.people).toEqual([alice]);
  });

  it("asks the PBX once when refreshes overlap", async () => {
    backend({ directory_refresh: ready("v1") });
    const store = useDirectoryStore.getState();
    await Promise.all([store.refresh(mailbox), store.refresh(mailbox)]);
    expect(invoke.mock.calls.filter(([c]) => c === "directory_refresh")).toHaveLength(1);
  });

  it("fetches a photo once, and drops it when the directory says it changed", async () => {
    backend({ directory_refresh: ready("v1"), directory_photo: new Uint8Array([1, 2, 3]).buffer });
    const store = useDirectoryStore.getState();
    await store.refresh(mailbox);
    await store.loadPhoto(mailbox, alice, 96);
    await store.loadPhoto(mailbox, alice, 96);
    expect(invoke.mock.calls.filter(([c]) => c === "directory_photo")).toHaveLength(1);
    expect(invoke).toHaveBeenCalledWith("directory_photo", { mailbox, extensionId: "e1", size: 96 });
    expect(useDirectoryStore.getState().photos[photoKey("a1", alice, 96)]).toBe("blob:photo");

    const changed = { ...alice, photo: { url: "/api/v1/me/directory/photos/e1", etag: "p2" } };
    backend({ directory_refresh: ready("v2", [changed]) });
    await store.refresh(mailbox);
    expect(useDirectoryStore.getState().photos[photoKey("a1", alice, 96)]).toBeUndefined();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:photo");
  });

  it("drops a photo that arrives after the directory moved on", async () => {
    backend({ directory_refresh: ready("v2", [{ ...alice, photo: { url: "/x", etag: "p2" } }]), directory_photo: new Uint8Array([1]).buffer });
    await useDirectoryStore.getState().refresh(mailbox);
    await useDirectoryStore.getState().loadPhoto(mailbox, alice, 96);
    expect(useDirectoryStore.getState().photos[photoKey("a1", alice, 96)]).toBeUndefined();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:photo");
  });

  it("records no photo for an empty answer", async () => {
    backend({ directory_photo: new ArrayBuffer(0) });
    await useDirectoryStore.getState().loadPhoto(mailbox, alice, 192);
    expect(useDirectoryStore.getState().photos[photoKey("a1", alice, 192)]).toBeNull();
  });

  it("refuses a picture that is not JPEG, PNG or WebP, or over 5 MB, before sending it", async () => {
    backend({});
    const gif = new File([new Uint8Array(10)], "a.gif", { type: "image/gif" });
    await expect(useDirectoryStore.getState().uploadPhoto(mailbox, gif)).rejects.toThrow("type");
    const big = { type: "image/png", size: 5 * 1024 * 1024 + 1, arrayBuffer: async () => new ArrayBuffer(0) } as unknown as File;
    await expect(useDirectoryStore.getState().uploadPhoto(mailbox, big)).rejects.toThrow("size");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("uploads the raw picture with its type, then refreshes", async () => {
    backend({ me_photo_upload: undefined, me_photo_remove: undefined, directory_refresh: ready("v3") });
    const png = new File([new Uint8Array([137, 80, 78, 71])], "me.png", { type: "image/png" });
    await useDirectoryStore.getState().uploadPhoto(mailbox, png);
    const call = invoke.mock.calls.find(([c]) => c === "me_photo_upload") ?? [];
    expect(call[1]).toEqual(new Uint8Array([137, 80, 78, 71]));
    expect(call[2]).toEqual({ headers: { "x-mailbox": JSON.stringify(mailbox), "x-content-type": "image/png" } });
    await useDirectoryStore.getState().removePhoto(mailbox);
    expect(invoke).toHaveBeenCalledWith("me_photo_remove", { mailbox });
    expect(useDirectoryStore.getState().byAccount.a1.version).toBe("v3");
  });
});
