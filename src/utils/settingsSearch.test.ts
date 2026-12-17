import { describe, expect, it } from "vitest";
import { createInstance } from "i18next";
import en from "../locales/en.json";
import es from "../locales/es.json";
import de from "../locales/de.json";
import fr from "../locales/fr.json";
import { accountSections } from "./accountSections";
import { searchSettings } from "./settingsSearch";

const pages = [
  { title: "Accounts", terms: ["Audio codecs", "Add account", "SIP"] },
  { title: "Audio devices", terms: ["Microphone", "Echo cancellation", "Automatic gain control"] },
  { title: "Langue et apparence", terms: ["Français", "Thème sombre", "Español"] },
];

describe("settings search", () => {
  it("preserves menu order for an empty search", () => {
    expect(searchSettings(pages, "  ").map(r => r.page)).toEqual(pages);
  });
  it("prioritizes titles over matches inside another section and shows what matched", () => {
    expect(searchSettings(pages, "audio")).toEqual([
      { page: pages[1] }, { page: pages[0], match: "Audio codecs" },
    ]);
  });
  it("finds settings by partial words, across a heading and a label, in either order", () => {
    expect(searchSettings(pages, "  MIC   aud ")).toEqual([{ page: pages[1], match: "Microphone" }]);
    expect(searchSettings(pages, "gain auto")).toEqual([{ page: pages[1], match: "Automatic gain control" }]);
    expect(searchSettings(pages, "gain SIP")).toEqual([]);
  });
  it("ignores accents and handles punctuation without treating input as a pattern", () => {
    expect(searchSettings(pages, "THEME")).toEqual([{ page: pages[2], match: "Thème sombre" }]);
    expect(searchSettings(pages, "espanol")).toHaveLength(1);
    expect(searchSettings(pages, "[.*")).toEqual([]);
  });
});

describe.each(Object.entries({ en, de, es, fr }))("account search in %s", (lang, translation) => {
  async function index() {
    const i18n = createInstance();
    await i18n.init({ resources: { [lang]: { translation } }, lng: lang });
    return [{ title: translation.settings.accounts, terms: accountSections(i18n.t) }];
  }

  it("links a translated control to the right section of the chosen account", async () => {
    const menu = await index();
    const { settings, wizard } = translation;
    for (const [query, section] of [
      [wizard.password, "login"],
      [settings.srtpMode, "connection"],
      [settings.recordingTone, "calls"],
      [settings.stripPrefix, "dialing"],
      [settings.codecPriority, "codecs"],
    ]) {
      expect(searchSettings(menu, query)).toMatchObject([{ section }]);
    }
  });

  it("recognizes codec numbers, names and partial paths without mixing unrelated fields", async () => {
    const menu = await index();
    for (const term of ["Opus", "G.711", "g711", "g729", "PCMU", "PCMA", "codecs"]) {
      expect(searchSettings(menu, term)).toMatchObject([{ section: "codecs" }]);
    }
    expect(searchSettings(menu, `${translation.settings.accounts} ${translation.settings.codecPriority} opu`))
      .toMatchObject([{ section: "codecs", match: "Opus" }]);
    expect(searchSettings(menu, "opus srtp")).toEqual([]);
  });
});
