import { useDeferredValue, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Box, Dialog, List, ListItemButton, TextField, Typography, alpha, useTheme } from "@mui/material";
import { useTranslation } from "react-i18next";
import type { CountryCode } from "libphonenumber-js";
import { useAppStore } from "../../stores/appStore";
import { useMessagingStore } from "../../stores/messagingStore";
import { useVoicemailStore } from "../../stores/voicemailStore";
import { useSearchUiStore } from "../../stores/searchStore";
import { searchAll, type SearchHit, type SearchKind } from "../../utils/search";
import { searchSourcesFrom } from "../../utils/searchSources";

/**
 * Cmd/Ctrl+K: one palette over contacts, calls, texts and voicemails. Choosing
 * a hit opens the view that holds it and selects the item there.
 */
export function CommandPalette() {
  const open = useSearchUiStore((s) => s.open);
  const setOpen = useSearchUiStore((s) => s.setOpen);
  const { t } = useTranslation();
  return (
    <Dialog
      open={open}
      onClose={() => setOpen(false)}
      fullWidth
      maxWidth="sm"
      aria-label={t("search.title")}
      slotProps={{ paper: { sx: { alignSelf: "flex-start", mt: "10vh", borderRadius: "12px" } } }}
    >
      {open && <PaletteBody onDone={() => setOpen(false)} />}
    </Dialog>
  );
}

const KIND_KEY: Record<SearchKind, string> = {
  contact: "search.kind.contact",
  call: "search.kind.call",
  sms: "search.kind.sms",
  voicemail: "search.kind.voicemail",
};

function optionId(index: number): string {
  return `search-option-${index}`;
}

/** Mounted only while open, so each opening starts with an empty query. */
function PaletteBody({ onDone }: { onDone: () => void }) {
  const { t } = useTranslation();
  const theme = useTheme();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const deferred = useDeferredValue(query);
  const listRef = useRef<HTMLUListElement>(null);

  const contacts = useAppStore((s) => s.contacts);
  const accounts = useAppStore((s) => s.accounts);
  const callHistory = useAppStore((s) => s.callHistory);
  const defaultCountry = useAppStore((s) => s.defaultCountry) as CountryCode;
  const messaging = useMessagingStore((s) => s.byAccount);
  const voicemail = useVoicemailStore((s) => s.byAccount);
  const localTranscripts = useVoicemailStore((s) => s.localTranscripts);

  const unknownCaller = t("search.unknownCaller");
  const sources = useMemo(
    () =>
      searchSourcesFrom({
        accounts,
        contacts,
        callHistory,
        messaging,
        voicemail,
        localTranscripts,
        defaultCountry,
        unknownCaller,
      }),
    [accounts, contacts, callHistory, messaging, voicemail, localTranscripts, defaultCountry, unknownCaller],
  );

  const hits = useMemo(() => searchAll(deferred, sources), [deferred, sources]);
  const trimmed = query.trim();

  useEffect(() => {
    document.getElementById(optionId(active))?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const choose = (hit: SearchHit) => {
    const app = useAppStore.getState();
    const ui = useSearchUiStore.getState();
    const target = hit.target;
    switch (target.view) {
      case "contacts":
        ui.setFocus({ view: "contacts", query: target.query });
        app.setCurrentView("contacts");
        break;
      case "history":
        ui.setFocus({ view: "history", entryId: target.entryId });
        app.setCurrentView("history");
        break;
      case "voicemail":
        app.setActiveAccount(target.accountId);
        ui.setFocus({ view: "voicemail", accountId: target.accountId, messageId: target.messageId });
        app.setCurrentView("voicemail");
        break;
      case "messages":
        app.setActiveAccount(target.accountId);
        useMessagingStore.getState().setRequested({
          accountId: target.accountId,
          didId: target.didId,
          number: target.number,
        });
        app.setCurrentView("messages");
        break;
    }
    onDone();
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (hits.length === 0) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActive((i) => (i + 1) % hits.length);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((i) => (i - 1 + hits.length) % hits.length);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const hit = hits[Math.min(active, hits.length - 1)];
      if (hit) choose(hit);
    }
  };

  const activeIndex = Math.min(active, Math.max(hits.length - 1, 0));

  return (
    <Box sx={{ p: 2 }}>
      <TextField
        autoFocus
        fullWidth
        size="small"
        value={query}
        placeholder={t("search.placeholder")}
        slotProps={{
          htmlInput: {
            "aria-label": t("search.title"),
            role: "combobox",
            "aria-expanded": hits.length > 0,
            "aria-controls": "search-results",
            "aria-activedescendant": hits.length > 0 ? optionId(activeIndex) : undefined,
            autoComplete: "off",
            spellCheck: false,
          },
        }}
        onChange={(e) => {
          setQuery(e.target.value);
          setActive(0);
        }}
        onKeyDown={onKeyDown}
      />

      {trimmed.length === 0 ? (
        <Typography variant="body2" sx={{ color: "text.secondary", mt: 2 }}>
          {t("search.hint")}
        </Typography>
      ) : hits.length === 0 ? (
        <Typography variant="body2" sx={{ color: "text.secondary", mt: 2 }}>
          {t("search.noResults")}
        </Typography>
      ) : (
        <List
          id="search-results"
          role="listbox"
          ref={listRef}
          dense
          disablePadding
          sx={{ mt: 1, maxHeight: "55vh", overflowY: "auto" }}
        >
          {hits.map((hit, index) => {
            const selected = index === activeIndex;
            return (
              <ListItemButton
                key={hit.key}
                id={optionId(index)}
                role="option"
                aria-selected={selected}
                selected={selected}
                onMouseMove={() => setActive(index)}
                onClick={() => choose(hit)}
                sx={{
                  borderRadius: "8px",
                  gap: 1.5,
                  "&.Mui-selected": { bgcolor: alpha(theme.palette.primary.main, 0.12) },
                }}
              >
                <Typography variant="caption" sx={{ color: "primary.main", minWidth: 72, fontWeight: 600 }}>
                  {t(KIND_KEY[hit.kind])}
                </Typography>
                <Box sx={{ minWidth: 0, flex: 1 }}>
                  <Typography variant="body2" noWrap sx={{ fontWeight: 500 }}>
                    {hit.title}
                  </Typography>
                  {hit.subtitle && (
                    <Typography variant="caption" noWrap sx={{ color: "text.secondary", display: "block" }}>
                      {hit.subtitle}
                    </Typography>
                  )}
                </Box>
              </ListItemButton>
            );
          })}
        </List>
      )}

      <Typography variant="caption" sx={{ color: "text.disabled", display: "block", mt: 1.5 }}>
        {t("search.scope")}
      </Typography>
    </Box>
  );
}
