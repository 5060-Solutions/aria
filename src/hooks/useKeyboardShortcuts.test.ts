import { describe, expect, it, vi } from "vitest";

// The hook module imports the SIP bridge and stores, which touch the Tauri
// runtime and browser globals on load, so stub them before importing it.
vi.mock("../stores/appStore", () => ({ useAppStore: { getState: vi.fn() } }));
vi.mock("../stores/searchStore", () => ({ useSearchUiStore: { getState: vi.fn() } }));
vi.mock("./useSip", () => ({
  hangupCall: vi.fn(),
  sipMute: vi.fn(),
  sipHold: vi.fn(),
  sipStartRecording: vi.fn(),
  sipStopRecording: vi.fn(),
  sipAnswer: vi.fn(),
}));
vi.mock("../utils/log", () => ({ log: { error: vi.fn() } }));

import { shortcutAllowedInEditable } from "./useKeyboardShortcuts";

describe("shortcutAllowedInEditable", () => {
  it("lets Mod+K through while a text field has focus", () => {
    expect(shortcutAllowedInEditable({ key: "k", shiftKey: false })).toBe(true);
  });

  it("lets Mod+Enter through while a text field has focus", () => {
    expect(shortcutAllowedInEditable({ key: "Enter", shiftKey: false })).toBe(true);
  });

  it("lets the end-call chord Mod+Shift+E through while a text field has focus", () => {
    expect(shortcutAllowedInEditable({ key: "e", shiftKey: true })).toBe(true);
  });

  it("matches the end-call chord case-insensitively, since Shift upper-cases e.key", () => {
    expect(shortcutAllowedInEditable({ key: "E", shiftKey: true })).toBe(true);
  });

  it("blocks plain Mod+E in a text field, which is not a shortcut", () => {
    expect(shortcutAllowedInEditable({ key: "e", shiftKey: false })).toBe(false);
  });

  it("blocks other letters so typing with Mod is not hijacked", () => {
    expect(shortcutAllowedInEditable({ key: "d", shiftKey: false })).toBe(false);
    expect(shortcutAllowedInEditable({ key: "m", shiftKey: false })).toBe(false);
    expect(shortcutAllowedInEditable({ key: "h", shiftKey: false })).toBe(false);
    expect(shortcutAllowedInEditable({ key: "r", shiftKey: false })).toBe(false);
  });
});
