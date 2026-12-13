import { create } from "zustand";

export type ToastSeverity = "error" | "warning" | "info" | "success";

export interface Toast {
  id: number;
  message: string;
  severity: ToastSeverity;
  /** What the toast is about, so it can be taken down when that changes (`clearTag`). */
  tag?: string;
}

interface ToastState {
  /** The toast on screen, if any. */
  current: Toast | null;
  /** Toasts waiting their turn, oldest first. */
  queue: Toast[];
  show: (message: string, severity?: ToastSeverity, tag?: string) => void;
  /** Close the current toast and bring on the next. */
  dismiss: () => void;
  /** Take down every toast, shown or waiting, with this tag. */
  clearTag: (tag: string) => void;
}

let nextId = 1;

/**
 * The app's one place to tell the user something went wrong away from a
 * form. Call actions used to fail silently: a rejected transfer, a call that
 * could not be placed, a hold that never reached the far end.
 */
export const useToastStore = create<ToastState>((set) => ({
  current: null,
  queue: [],
  show: (message, severity = "error", tag) =>
    set((s) => {
      // The same message twice in a row (a double click, a repeated failure)
      // is one toast.
      const last = s.queue.length > 0 ? s.queue[s.queue.length - 1] : s.current;
      if (last && last.message === message && last.severity === severity) return s;
      const toast: Toast = { id: nextId++, message, severity, ...(tag ? { tag } : {}) };
      return s.current ? { queue: [...s.queue, toast] } : { current: toast };
    }),
  dismiss: () =>
    set((s) => ({
      current: s.queue[0] ?? null,
      queue: s.queue.slice(1),
    })),
  clearTag: (tag) =>
    set((s) => {
      const queue = s.queue.filter((t) => t.tag !== tag);
      if (s.current?.tag !== tag) return queue.length === s.queue.length ? s : { queue };
      return { current: queue[0] ?? null, queue: queue.slice(1) };
    }),
}));

/** Show an error toast. Usable outside React. */
export function notifyError(message: string): void {
  useToastStore.getState().show(message, "error");
}

/** The text of a rejected promise: backend commands reject with a string. */
export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  // The backend's structured errors ({ code, message }).
  if (e && typeof e === "object" && "message" in e && typeof e.message === "string") return e.message;
  return String(e);
}
