import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const toasts = vi.hoisted(() => ({ errors: [] as string[] }));
vi.mock("../stores/toastStore", () => ({ notifyError: (m: string) => toasts.errors.push(m) }));
vi.mock("../i18n", () => ({ default: { t: (k: string) => k } }));

const store = new Map<string, string>();
vi.stubGlobal("localStorage", {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
  removeItem: (k: string) => void store.delete(k),
});

const { reportAtRestProblem } = await import("./atRestNotice");
const { checkAtRest, startFresh, tryAgain } = await import("./atRestRecovery");

const lost = { code: "keyLost", message: "gone" } as const;

beforeEach(() => {
  store.clear();
  toasts.errors.length = 0;
  invoke.mockReset();
});

describe("the notice", () => {
  it("is shown once for a problem, not at every launch", () => {
    reportAtRestProblem(lost);
    reportAtRestProblem(lost); // another entry, or the next launch
    expect(toasts.errors).toHaveLength(1);
  });

  it("is shown again for a different problem", () => {
    reportAtRestProblem(lost);
    reportAtRestProblem({ code: "keyUnavailable", message: "locked" });
    expect(toasts.errors).toHaveLength(2);
  });

  it("is shown again if the problem went away and came back", async () => {
    reportAtRestProblem(lost);
    invoke.mockResolvedValueOnce(null);
    await checkAtRest();
    reportAtRestProblem(lost);
    expect(toasts.errors).toHaveLength(2);
  });

  it("points to Settings", () => {
    reportAtRestProblem(lost);
    expect(toasts.errors[0]).toContain("security.settingsHint");
  });
});

describe("recovery", () => {
  it("checkAtRest reports the backend's problem", async () => {
    invoke.mockResolvedValueOnce(lost);
    await expect(checkAtRest()).resolves.toEqual(lost);
  });

  it("start fresh asks the backend to move the data aside, then lets waiting entries save", async () => {
    reportAtRestProblem(lost);
    invoke.mockResolvedValueOnce({ storeEntries: 2, recordings: 3 });

    const report = await startFresh();

    expect(invoke).toHaveBeenCalledWith("at_rest_start_fresh");
    expect(report).toEqual({ storeEntries: 2, recordings: 3 });
    // The problem is over, so a future one is announced again.
    reportAtRestProblem(lost);
    expect(toasts.errors).toHaveLength(2);
  });

  it("start fresh surfaces the backend's reason when it cannot, and forgets nothing", async () => {
    reportAtRestProblem(lost);
    invoke.mockRejectedValueOnce({ code: "keyUnavailable", message: "keychain locked" });

    await expect(startFresh()).rejects.toMatchObject({ code: "keyUnavailable", message: "keychain locked" });
    reportAtRestProblem(lost);
    expect(toasts.errors).toHaveLength(1);
  });

  it("try again re-checks and reports what is still wrong", async () => {
    invoke.mockResolvedValueOnce({ code: "keyUnavailable", message: "locked" });
    await expect(tryAgain()).resolves.toMatchObject({ code: "keyUnavailable" });
    invoke.mockResolvedValueOnce(null);
    await expect(tryAgain()).resolves.toBeNull();
  });
});
