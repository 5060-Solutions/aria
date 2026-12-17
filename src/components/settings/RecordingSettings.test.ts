import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import type * as RecordingPage from "./RecordingSettings";

vi.mock("../../hooks/useSip", () => ({
  getDefaultRecordingsDir: vi.fn(),
  openRecordingsFolder: vi.fn(),
}));

let page: typeof RecordingPage;
beforeAll(async () => {
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {} });
  vi.stubGlobal("navigator", { language: "en-US" });
  await import("../../i18n");
  page = await import("./RecordingSettings");
});
afterAll(() => vi.unstubAllGlobals());

function render(initial?: string) {
  const html = renderToStaticMarkup(createElement(page.RecordingSettings, { initial }));
  const selected = [...html.matchAll(/<button [^>]*role="tab"[^>]*>/g)]
    .filter(([tag]) => tag.includes('aria-selected="true"'))
    .map(([tag]) => tag.match(/aria-controls="recording-panel-([^"]+)"/)?.[1]);
  return { html, selected };
}

describe("recording settings", () => {
  it("opens with captions and the recordings folder", () => {
    const { html, selected } = render();
    expect(selected).toEqual(["general"]);
    expect(html).toContain("Live captions");
    expect(html).toContain("Call recordings");
  });

  it.each(["models", "transcripts"])("opens only the requested %s panel from search", (id) => {
    const { html, selected } = render(id);
    expect(selected).toEqual([id]);
    expect(html).not.toContain("Live captions");
    expect(html).not.toContain("Call recordings");
  });

  it("falls back to General when a destination no longer exists", () => {
    expect(render("unknown").selected).toEqual(["general"]);
  });
});
