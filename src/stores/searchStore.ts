import { create } from "zustand";

/**
 * Something the search palette asked a view to show. A view takes it when it
 * mounts or when it is already on screen, selects the item, and clears it, so
 * a later visit does not select it again.
 */
export type FocusRequest =
  | { view: "history"; entryId: string }
  | { view: "contacts"; query: string }
  | { view: "voicemail"; accountId: string; messageId: string };

interface SearchUiState {
  open: boolean;
  focus: FocusRequest | null;
  setOpen: (open: boolean) => void;
  toggleOpen: () => void;
  setFocus: (focus: FocusRequest) => void;
  clearFocus: () => void;
}

/** The palette's open state and the one pending view focus. Not persisted. */
export const useSearchUiStore = create<SearchUiState>((set) => ({
  open: false,
  focus: null,
  setOpen: (open) => set({ open }),
  toggleOpen: () => set((s) => ({ open: !s.open })),
  setFocus: (focus) => set({ focus }),
  clearFocus: () => set({ focus: null }),
}));
