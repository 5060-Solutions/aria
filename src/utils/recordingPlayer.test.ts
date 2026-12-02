import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { createRecordingPlayer, type PlayerDeps } from "./recordingPlayer";

type FakeAudio = { url: string; paused: boolean; onended: ((ev: Event) => void) | null; play: () => Promise<void>; pause: () => void };

function setup(
  audioFor: (path: string) => ArrayBuffer | Promise<ArrayBuffer> = () => new ArrayBuffer(4),
  playImpl: () => Promise<void> = async () => {},
) {
  const audios: FakeAudio[] = [];
  const revoked: string[] = [];
  let n = 0;
  const deps: PlayerDeps = {
    fetchAudio: async (path) => audioFor(path),
    createUrl: () => `blob:${++n}`,
    revokeUrl: (u) => void revoked.push(u),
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
  return { player: createRecordingPlayer(deps), audios, revoked };
}

describe("recording player", () => {
  it("plays the decrypted audio from a blob URL and releases it when it ends", async () => {
    const { player, audios, revoked } = setup();

    await player.play("/r/a.wav");
    expect(audios).toHaveLength(1);
    expect(audios[0].play).toHaveBeenCalled();

    audios[0].onended?.(new Event("ended"));
    expect(revoked).toEqual(["blob:1"]);
  });

  it("stops the recording that is playing before starting another", async () => {
    const { player, audios, revoked } = setup();

    await player.play("/r/a.wav");
    await player.play("/r/b.wav");

    expect(audios[0].paused).toBe(true);
    expect(revoked).toEqual(["blob:1"]);
    expect(audios).toHaveLength(2);
  });

  it("plays only the latest of two quick requests", async () => {
    let release!: (b: ArrayBuffer) => void;
    const slow = new Promise<ArrayBuffer>((r) => (release = r));
    const { player, audios } = setup((p) => (p === "/r/a.wav" ? slow : new ArrayBuffer(4)));

    const first = player.play("/r/a.wav");
    await player.play("/r/b.wav");
    release(new ArrayBuffer(4));
    await first;

    expect(audios).toHaveLength(1);
  });

  it("releases the audio and reports it when playback cannot start", async () => {
    const { player, revoked } = setup(undefined, () => Promise.reject(new Error("no audio device")));

    await expect(player.play("/r/a.wav")).rejects.toThrow("no audio device");
    expect(revoked).toEqual(["blob:1"]);
  });

  it("surfaces a backend failure (key lost) to the caller and plays nothing", async () => {
    const { player, audios } = setup(() => {
      throw { code: "keyLost", message: "gone" };
    });

    await expect(player.play("/r/a.wav")).rejects.toMatchObject({ code: "keyLost" });
    expect(audios).toHaveLength(0);
  });
});
