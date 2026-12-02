import { convertFileSrc, invoke } from "@tauri-apps/api/core";

/**
 * Plays a recording by streaming it.
 *
 * Recordings are encrypted on disk, so they cannot be handed to the system's
 * audio player by path. The audio element loads them from the `aria-rec`
 * scheme instead, which decrypts and answers each byte-range request as the
 * element makes it (see `recording_stream.rs`). Memory stays at a few
 * hundred kilobytes however long the call was, seeking works, and nothing is
 * written anywhere as plaintext.
 */
export interface PlayerDeps {
  /** Rejects with the backend's reason when the recording cannot be opened (key missing, file damaged). */
  check: (path: string) => Promise<void>;
  /** The URL the audio element loads the recording from. */
  urlFor: (path: string) => string;
  makeAudio: (url: string) => { play: () => Promise<void>; pause: () => void; onended: ((ev: Event) => void) | null };
}

export const RECORDING_SCHEME = "aria-rec";

export function createRecordingPlayer(deps: PlayerDeps) {
  let current: { audio: { pause: () => void } } | null = null;
  // A newer request supersedes one still waiting on its check, so two quick
  // clicks play one recording, not both.
  let latest = 0;

  const stop = () => {
    if (!current) return;
    current.audio.pause();
    current = null;
  };

  return {
    stop,
    async play(path: string): Promise<void> {
      const mine = ++latest;
      stop();
      await deps.check(path);
      if (mine !== latest) return;
      const audio = deps.makeAudio(deps.urlFor(path));
      current = { audio };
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
  check: async (path) => {
    await invoke("probe_recording", { path });
  },
  urlFor: (path) => convertFileSrc(path, RECORDING_SCHEME),
  makeAudio: (url) => new Audio(url),
});

export const playRecordingAudio = player.play;
