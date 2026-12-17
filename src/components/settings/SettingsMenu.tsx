import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Box, IconButton, InputBase, ListItemButton, Typography, alpha } from "@mui/material";
import ArrowBackRounded from "@mui/icons-material/ArrowBackRounded";
import ChevronRightRounded from "@mui/icons-material/ChevronRightRounded";
import CloseRounded from "@mui/icons-material/CloseRounded";
import SearchRounded from "@mui/icons-material/SearchRounded";
import { useTranslation } from "react-i18next";
import { updatePlatform } from "../../stores/updateStore";
import { searchSettings, type SettingsTerm } from "../../utils/settingsSearch";
import { DataProtection } from "./DataProtection";

export interface SettingsPage {
  id: string;
  group: "profile" | "calling" | "app";
  title: string;
  icon: ReactNode;
  summary?: string;
  terms: readonly SettingsTerm[];
  content: ReactNode | ((section?: string) => ReactNode);
}

export function SettingsMenu({ pages, accountSection }: { pages: SettingsPage[]; accountSection?: string }) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(accountSection ? "accounts" : null);
  const [entrySection, setEntrySection] = useState(accountSection);
  const search = useRef<HTMLInputElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const opener = useRef<HTMLButtonElement | null>(null);
  const page = pages.find((item) => item.id === selected);
  const filtering = !!query.trim();
  const results = searchSettings(pages, query);
  const groups = filtering ? [null] : (["profile", "calling", "app"] as const);

  // Keep the menu mounted to preserve search and scroll position. Mount only
  // the open page: e.g. the audio test and assistant token have page lifetimes.
  useLayoutEffect(() => {
    if (selected) back.current?.focus({ preventScroll: true });
    else if (opener.current) {
      if (opener.current.isConnected) opener.current.focus({ preventScroll: true });
      else search.current?.focus();
      opener.current = null;
    }
  }, [selected]);

  useEffect(() => {
    const shortcuts = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || document.querySelector('[role="dialog"], [role="menu"], [role="listbox"]')) return;
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "f") {
        event.preventDefault();
        // A hidden menu cannot be focused until after the page closes.
        const focus = () => {
          search.current?.focus();
          search.current?.select();
        };
        if (selected) {
          opener.current = null;
          setSelected(null);
          requestAnimationFrame(focus);
        } else focus();
      } else if (event.key === "Escape") {
        if (selected) setSelected(null);
        else if (query) {
          setQuery("");
          search.current?.focus();
        }
      }
    };
    window.addEventListener("keydown", shortcuts);
    return () => window.removeEventListener("keydown", shortcuts);
  }, [query, selected]);

  return (
    <Box sx={{ height: "100%", maxWidth: 580, mx: "auto", display: "flex", flexDirection: "column" }}>
      <Box sx={{
        display: page ? "none" : "flex", flexDirection: "column", minHeight: 0, height: "100%",
        "--row": "clamp(35px, calc(6vh - 1px), 46px)",
      }}>
        <Box sx={{ px: 2, py: 1.25, "@media (max-height: 660px)": { py: 0.75 } }}>
          <Typography component="h1" variant="h6" sx={{ fontWeight: 650, mb: 0.75, lineHeight: 1.4 }}>
            {t("settings.title")}
          </Typography>
          <InputBase
            type="search"
            inputRef={search}
            fullWidth
            value={query}
            placeholder={t("settings.menu.search")}
            inputProps={{ "aria-label": t("settings.menu.search"), "aria-controls": "settings-list" }}
            startAdornment={<SearchRounded sx={{ fontSize: 19, color: "text.secondary", mr: 1 }} />}
            endAdornment={query ? (
              <IconButton size="small" aria-label={t("common.clear")} onClick={() => {
                setQuery("");
                search.current?.focus();
              }}>
                <CloseRounded sx={{ fontSize: 16 }} />
              </IconButton>
            ) : (
              <Typography component="kbd" variant="caption" aria-hidden sx={{ color: "text.secondary", whiteSpace: "nowrap", mr: 0.5 }}>
                {updatePlatform === "macos" ? "⌘F" : "Ctrl F"}
              </Typography>
            )}
            onChange={(event) => {
              setQuery(event.target.value);
              scroller.current?.scrollTo(0, 0);
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              const first = list.current?.querySelector("button");
              if (event.key === "ArrowDown") {
                event.preventDefault();
                first?.focus();
              } else if (event.key === "Enter" && filtering) {
                event.preventDefault();
                first?.click();
              } else if (event.key === "Escape") {
                event.preventDefault();
                setQuery("");
              }
            }}
            sx={{
              pl: 1.25, pr: 0.75, gap: 0.25, fontSize: "0.875rem", minHeight: 38, "@media (max-height: 660px)": { minHeight: 34 },
              bgcolor: "action.hover", border: "1px solid", borderColor: "divider", borderRadius: "12px",
              "&.Mui-focused": { borderColor: "primary.main" },
              "& input::-webkit-search-cancel-button": { display: "none" },
            }}
          />
        </Box>
        <Box ref={scroller} sx={{ minHeight: 0, overflowY: "auto", pb: 1.25 }}>
          <DataProtection />
          <Box
            component="nav" id="settings-list" ref={list} aria-label={t("settings.title")} sx={{ px: 2 }}
            onKeyDown={(event) => {
              if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
              const rows = Array.from(event.currentTarget.querySelectorAll("button"));
              const index = rows.findIndex(row => row === event.target);
              if (index < 0) return;
              event.preventDefault();
              if (event.key === "ArrowUp" && index === 0) search.current?.focus();
              else rows[index + (event.key === "ArrowDown" ? 1 : -1)]?.focus();
            }}
          >
            {groups.map(group => {
              const items = group ? results.filter(result => result.page.group === group) : results;
              if (!items.length) return null;
              return (
                <Box key={group ?? "results"}>
                  {group && group !== "profile" && (
                    <Typography component="h2" variant="caption" sx={{
                      mt: 1, mb: 0.5, px: 0.75, color: "text.secondary", fontWeight: 600, lineHeight: 1.4,
                      "@media (max-height: 660px)": { mt: 0.75, mb: 0.25 },
                    }}>
                      {t(group === "calling" ? "settings.menu.calling" : "settings.menu.app")}
                    </Typography>
                  )}
                  <Box sx={{
                    borderRadius: "15px", overflow: "hidden", bgcolor: "background.paper",
                    border: "1px solid", borderColor: "divider",
                  }}>
                    {items.map(({ page: item, match }) => (
                      <ListItemButton
                        key={item.id}
                        component="button"
                        type="button"
                        onClick={(event) => {
                          opener.current = event.currentTarget;
                          setEntrySection(undefined);
                          setSelected(item.id);
                        }}
                        sx={{
                          display: "flex", width: "100%", px: 1.5, gap: 1.25,
                          minHeight: item.group === "profile" ? "calc(var(--row) + 16px)" : "var(--row)", py: 0.625,
                          borderRadius: 0, textAlign: "left",
                          "& + &": { borderTop: "1px solid", borderColor: (theme) => alpha(theme.palette.text.primary, 0.065) },
                          "&.Mui-focusVisible": { boxShadow: (theme) => "inset 0 0 0 2px " + theme.palette.primary.main },
                        }}
                      >
                        <Box component="span" aria-hidden sx={{ display: "flex", color: "primary.main", fontSize: 20 }}>
                          {item.icon}
                        </Box>
                        <Box component="span" sx={{ flex: 1, minWidth: 0 }}>
                          <Typography component="span" variant="body2" sx={{ display: "block", fontWeight: 550 }}>
                            {item.title}
                          </Typography>
                          {(match || item.summary) && (
                            <Typography component="span" variant="caption" noWrap
                              sx={{ display: "block", color: "text.secondary", lineHeight: 1.45 }}>
                              {match || item.summary}
                            </Typography>
                          )}
                        </Box>
                        <ChevronRightRounded sx={{ fontSize: 19, color: "text.secondary" }} />
                      </ListItemButton>
                    ))}
                  </Box>
                </Box>
              );
            })}
            {!results.length && (
              <Box role="status" sx={{ textAlign: "center", pt: 5, px: 1 }}>
                <Typography variant="subtitle2">{t("settings.menu.noResults")}</Typography>
                <Typography variant="body2" color="text.secondary" sx={{ mt: 0.5 }}>{t("settings.menu.tryAgain")}</Typography>
              </Box>
            )}
          </Box>
        </Box>
      </Box>
      {page && (
        <>
          <Box sx={{ display: "flex", gap: 1, alignItems: "center", px: 1.5, py: 1.25, borderBottom: 1, borderColor: "divider" }}>
            <IconButton ref={back} size="small" aria-label={t("settings.menu.back")} onClick={() => setSelected(null)}>
              <ArrowBackRounded fontSize="small" />
            </IconButton>
            <Typography component="h1" id="settings-page" variant="h6" sx={{ fontSize: "1.1rem", fontWeight: 600 }}>
              {page.title}
            </Typography>
          </Box>
          <Box component="section" aria-labelledby="settings-page" sx={{ overflowY: "auto", minHeight: 0, p: 2 }}>
            {typeof page.content === "function"
              ? page.content(entrySection ?? results.find(result => result.page === page)?.section)
              : page.content}
          </Box>
        </>
      )}
    </Box>
  );
}
