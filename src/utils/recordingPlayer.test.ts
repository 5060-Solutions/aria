import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), convertFileSrc: (p: string, scheme: string) => `${scheme}://localhost/${encodeURIComponent(p)}` }));

import { createRecordingPlayer, type PlayerDeps } from "./recordingPlayer";

type FakeAudio = { url: string; paused: boolean; onended: ((ev: Event) => void) | null; play: () => Promise<void>; pause: () => void };

function setup(
  checkFor: (path: string) => void | Promise<void> = () => {},
  playImpl: () => Promise<void> = async () => {},
) {
  const audios: FakeAudio[] = [];
  const deps: PlayerDeps = {
    check: async (path) => checkFor(path),
    urlFor: (path) => `aria-rec://localhost/${encodeURIComponent(path)}`,
    makeAudio: (url) => {
      const a: FakeAudio = {
        url,
        paused: false,
        onended: null,
        play: vi.fn(playImpl),
        pause() {
          a.paused = true;
        },
      };
      audios.push(a);
      return a;
    },
  };
  return { player: createRecordingPlayer(deps), audios };
}

describe("recording player", () => {
  it("points the audio element at the streaming scheme, never at a buffer of the whole call", async () => {
    const { player, audios } = setup();

    await player.play("/r/a b.wav");

    expect(audios).toHaveLength(1);
    expect(audios[0].url).toBe("aria-rec://localhost/%2Fr%2Fa%20b.wav");
    expect(audios[0].play).toHaveBeenCalled();
  });

  it("stops the recording that is playing before starting another", async () => {
    const { player, audios } = setup();

    await player.play("/r/a.wav");
    await player.play("/r/b.wav");

    expect(audios[0].paused).toBe(true);
    expect(audios).toHaveLength(2);
  });

  it("lets go of the recording when it ends", async () => {
    const { player, audios } = setup();
    await player.play("/r/a.wav");
    audios[0].onended?.(new Event("ended"));
    expect(audios[0].paused).toBe(true);
  });

  it("plays only the latest of two quick requests", async () => {
    let release!: () => void;
    const slow = new Promise<void>((r) => (release = r));
    const { player, audios } = setup((p) => (p === "/r/a.wav" ? slow : undefined));

    const first = player.play("/r/a.wav");
    await player.play("/r/b.wav");
    release();
    await first;

    expect(audios).toHaveLength(1);
    expect(audios[0].url).toContain("b.wav");
  });

  it("stops and reports it when playback cannot start", async () => {
    const { player, audios } = setup(undefined, () => Promise.reject(new Error("no audio device")));

    await expect(player.play("/r/a.wav")).rejects.toThrow("no audio device");
    expect(audios[0].paused).toBe(true);
  });

  it("surfaces a backend failure (key lost) to the caller and plays nothing", async () => {
    const { player, audios } = setup(() => {
      throw { code: "keyLost", message: "gone" };
    });

    await expect(player.play("/r/a.wav")).rejects.toMatchObject({ code: "keyLost" });
    expect(audios).toHaveLength(0);
  });
});
