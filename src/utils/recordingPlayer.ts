import { invoke } from "@tauri-apps/api/core";

/**
 * Plays a recording from memory.
 *
 * Recordings are encrypted on disk, so they cannot be handed to the system's
 * audio player by path. The backend decrypts and sends the audio; it is played
 * from a blob URL here and never written anywhere as plaintext.
 */
export interface PlayerDeps {
  fetchAudio: (path: string) => Promise<ArrayBuffer>;
  createUrl: (blob: Blob) => string;
  revokeUrl: (url: string) => void;
  makeAudio: (url: string) => { play: () => Promise<void>; pause: () => void; onended: ((ev: Event) => void) | null };
}

export function createRecordingPlayer(deps: PlayerDeps) {
  let current: { audio: { pause: () => void }; url: string } | null = null;
  // A newer request supersedes one still waiting for its audio, so two quick
  // clicks play one recording, not both.
  let latest = 0;

  const stop = () => {
    if (!current) return;
    current.audio.pause();
    deps.revokeUrl(current.url);
    current = null;
  };

  return {
    stop,
    async play(path: string): Promise<void> {
      const mine = ++latest;
      stop();
      const bytes = await deps.fetchAudio(path);
      if (mine !== latest) return;
      const url = deps.createUrl(new Blob([bytes], { type: "audio/wav" }));
      const audio = deps.makeAudio(url);
      current = { audio, url };
      audio.onended = () => {
        if (current?.audio === audio) stop();
      };
      try {
        await audio.play();
      } catch (e) {
        if (current?.audio === audio) stop();
        throw e;
      }
    },
  };
}

const player = createRecordingPlayer({
  fetchAudio: (path) => invoke<ArrayBuffer>("read_recording_audio", { path }),
  createUrl: (blob) => URL.createObjectURL(blob),
  revokeUrl: (url) => URL.revokeObjectURL(url),
  makeAudio: (url) => new Audio(url),
});

export const playRecordingAudio = player.play;
