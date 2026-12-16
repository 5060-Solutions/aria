import { useState, useMemo, useCallback, useEffect, useRef } from "react";
import { Box, Button, IconButton, alpha, useTheme, Typography, Autocomplete, TextField, Paper, Popper, Tooltip } from "@mui/material";
import VideocamOutlinedIcon from "@mui/icons-material/VideocamOutlined";
import { openPreview, useVideoStore, videoEligible } from "../../video/camera";
import PublicIcon from "@mui/icons-material/Public";
import CallIcon from "@mui/icons-material/Call";
import BackspaceOutlinedIcon from "@mui/icons-material/BackspaceOutlined";
import CancelRoundedIcon from "@mui/icons-material/CancelRounded";
import { motion, AnimatePresence } from "framer-motion";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { notifyError } from "../../stores/toastStore";
import { placeCall } from "../../hooks/useSip";
import { CallFromDeviceMenu } from "../call/CallFromDeviceMenu";
import { dialUri } from "../../utils/sipUri";
import { contactForAddress, contactForNumber, contactLine, dialerMatches } from "../../utils/callerDisplay";
import { directTarget } from "../../utils/directSip";
import { dialInputKind, dialPaste, dialTargetError } from "../../utils/dialTarget";
import type { Contact } from "../../types/sip";
import { DialerButton } from "./DialerButton";
import { parsePhoneNumber, type CountryCode, getCountries, getCountryCallingCode } from "libphonenumber-js";
import { useFitFont } from "../../hooks/useFitFont";
import { dialHint, formatAsYouType } from "../../utils/phoneFormat";

const keys = [
  { digit: "1", letters: "" },
  { digit: "2", letters: "ABC" },
  { digit: "3", letters: "DEF" },
  { digit: "4", letters: "GHI" },
  { digit: "5", letters: "JKL" },
  { digit: "6", letters: "MNO" },
  { digit: "7", letters: "PQRS" },
  { digit: "8", letters: "TUV" },
  { digit: "9", letters: "WXYZ" },
  { digit: "*", letters: "" },
  { digit: "0", letters: "+" },
  { digit: "#", letters: "" },
];

const popularCountries: CountryCode[] = ["US", "GB", "CA", "AU", "DE", "FR", "ES", "IT", "JP", "CN", "IN", "BR", "MX"];

function getFlagEmoji(countryCode: string): string {
  const codePoints = countryCode
    .toUpperCase()
    .split("")
    .map((char) => 127397 + char.charCodeAt(0));
  return String.fromCodePoint(...codePoints);
}

export function Dialer() {
  const { t, i18n } = useTranslation();
  const dialInput = useAppStore((s) => s.dialInput);
  const appendDigit = useAppStore((s) => s.appendDigit);
  const clearDialInput = useAppStore((s) => s.clearDialInput);
  const setDialInput = useAppStore((s) => s.setDialInput);
  const defaultCountry = useAppStore((s) => s.defaultCountry) as CountryCode;
  const setDefaultCountry = useAppStore((s) => s.setDefaultCountry);
  const theme = useTheme();

  const accounts = useAppStore((s) => s.accounts);
  const activeAccountId = useAppStore((s) => s.activeAccountId);
  const contacts = useAppStore((s) => s.contacts);
  const directSipEnabled = useAppStore((s) => s.directSipEnabled);
  const directUri = directTarget(dialInput, directSipEnabled);
  const kind = dialInputKind(dialInput);
  const typingName = kind === "name";
  const matches = useMemo(() => dialerMatches(dialInput, contacts), [dialInput, contacts]);
  const activeAccount = accounts.find((a) => a.id === activeAccountId);
  const error = dialTargetError(dialInput, activeAccount?.transport);
  const canCall = !error && (kind === "number" || kind === "address" || (typingName && matches.length > 0));

  const videoReady = useVideoStore((s) => s.feature === "ready");
  const providerUri = videoReady && canCall && activeAccount && !typingName
    ? dialUri(dialInput, activeAccount, defaultCountry) : null;
  const videoAvailable = videoReady && (directUri || providerUri) &&
    videoEligible(dialInput) && videoEligible(providerUri ?? directUri ?? "");
  const previewVideo = () => {
    const current = useAppStore.getState();
    if (!videoAvailable || !current.videoEnabled || current.dialInput !== dialInput ||
        current.activeAccountId !== activeAccountId) return;
    void openPreview({
      action: "dial", input: dialInput, accountId: activeAccountId, direct: directUri, provider: providerUri,
      name: kind === "address" ? contactForAddress(dialInput, contacts)?.name : contactForNumber(dialInput, contacts)?.name,
    });
  };

  const [countryPickerOpen, setCountryPickerOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  
  const countryDisplayNames = useMemo(() => {
    return new Intl.DisplayNames([i18n.language], { type: "region" });
  }, [i18n.language]);
  
  const getCountryName = useCallback((code: string) => {
    try {
      return countryDisplayNames.of(code) || code;
    } catch {
      return code;
    }
  }, [countryDisplayNames]);

  // Keep cursor positions stable when editing. Phone formatting is only a
  // display aid and must never rewrite a SIP user or port.
  const formattedNumber = !editing && kind === "number" ? formatAsYouType(dialInput, defaultCountry) : dialInput;
  const hint = (() => {
    if (directUri && error) return t("dialer.providerTls");
    if (error) return t(error);
    if (kind === "number") return dialHint(dialInput, defaultCountry);
    if (kind !== "address") return null;
    if (directSipEnabled && dialInput.includes("@[")) return t("dialer.directIpv4");
    if (!activeAccount && !directSipEnabled && directTarget(dialInput, true)) return t("dialer.enableDirect");
    if (directUri?.startsWith("sips:")) return t("dialer.directTls");
    if (directUri && !activeAccount) return t("dialer.directAnonymous");
    return null;
  })();
  const numberRef = useRef<HTMLInputElement>(null);
  useFitFont(numberRef, formattedNumber || t("dialer.enterNumber"), 35, kind === "address" ? 13 : 16);

  const detectedCountry = useMemo(() => {
    if (kind !== "number") return null;
    
    // For numbers starting with +, try to detect country from calling code
    if (dialInput.startsWith("+")) {
      const digits = dialInput.slice(1).replace(/\D/g, "");
      if (digits.length >= 1) {
        // Check country codes (1-3 digits) - try longest match first
        for (const len of [3, 2, 1]) {
          if (digits.length >= len) {
            const codeToCheck = digits.slice(0, len);
            // Find country with this calling code
            for (const country of getCountries()) {
              try {
                if (getCountryCallingCode(country) === codeToCheck) {
                  return country;
                }
              } catch {
                continue;
              }
            }
          }
        }
      }
    }
    
    // Fall back to parsing complete numbers
    if (dialInput.length >= 3) {
      try {
        const parsed = parsePhoneNumber(dialInput, defaultCountry);
        return parsed?.country || null;
      } catch {
        return null;
      }
    }
    
    return null;
  }, [kind, dialInput, defaultCountry]);

  const displayCountry = detectedCountry || defaultCountry;
  
  // Determine if we should show the country selector (hide for extensions and when auto-country code is disabled)
  const digits = dialInput.replace(/\D/g, "");
  const isInternational = dialInput.startsWith("+");
  const autoCountryCode = activeAccount?.autoCountryCode ?? false;
  const showCountrySelector = (kind === "empty" || kind === "number" || dialInput === "+") && (autoCountryCode
    ? (!dialInput || isInternational || digits.length > 6)
    : isInternational);

  const callContact = useCallback(
    async (contact: Contact) => {
      if (!activeAccountId || !activeAccount) return;
      await placeCall({
        uri: dialUri(contact.uri.trim() || contact.phone || "", activeAccount, defaultCountry),
        accountId: activeAccountId,
        remoteName: contact.name,
      }).catch(() => {});
      clearDialInput();
    },
    [activeAccountId, activeAccount, defaultCountry, clearDialInput],
  );

  const handleCall = useCallback(async () => {
    if (!canCall || !activeAccountId || !activeAccount) return;
    // A key press can follow a paste before React updates this handler.
    // Never submit an earlier value while a replacement is pending.
    if (useAppStore.getState().dialInput !== dialInput) return;
    // A name in the box calls the best match; no match, no call.
    if (typingName) {
      if (matches[0]) await callContact(matches[0]);
      return;
    }
    const uri = dialUri(dialInput, activeAccount, defaultCountry);

    // If the call cannot be placed, placeCall removes it and tells the user
    // in the app toast; nothing more to do here.
    await placeCall({
      uri,
      accountId: activeAccountId,
      remoteName: kind === "address"
        ? contactForAddress(uri, contacts)?.name
        : contactForNumber(dialInput, contacts)?.name,
    }).catch(() => {});
  }, [canCall, kind, dialInput, activeAccountId, activeAccount, defaultCountry, typingName, matches, callContact, contacts]);

  // Direct or the explicit Direct choice in video preview. Enter, contacts,
  // links and subsequent calls retain the normal provider behavior.
  const callDirect = async () => {
    const current = useAppStore.getState();
    if (!directUri || current.dialInput !== dialInput || !current.directSipEnabled) return;
    await placeCall({
      uri: directUri,
      accountId: activeAccount?.id ?? "direct",
      remoteName: contactForAddress(directUri, contacts)?.name,
    }, { direct: true }).catch(() => {});
  };

  // Read the store, not the render's dialInput: two deletes before a
  // re-render must remove two characters.
  const handleBackspace = useCallback(() => {
    setDialInput(useAppStore.getState().dialInput.slice(0, -1));
  }, [setDialInput]);

  const backspaceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const startHoldToClear = useCallback(() => {
    if (backspaceTimerRef.current) clearTimeout(backspaceTimerRef.current);
    backspaceTimerRef.current = setTimeout(() => {
      clearDialInput();
      backspaceTimerRef.current = null;
    }, 450);
  }, [clearDialInput]);

  const stopHoldToClear = useCallback(() => {
    if (backspaceTimerRef.current) {
      clearTimeout(backspaceTimerRef.current);
      backspaceTimerRef.current = null;
    }
  }, []);

  useEffect(() => {
    return () => {
      if (backspaceTimerRef.current) clearTimeout(backspaceTimerRef.current);
    };
  }, []);

  // Native paste covers Cmd+V on macOS and Ctrl+V on Windows/Linux.
  useEffect(() => {
    const handlePaste = (event: ClipboardEvent) => {
      const target = event.target;
      if (
        event.defaultPrevented || useVideoStore.getState().preview ||
        (target !== numberRef.current && target instanceof HTMLElement &&
          (target.closest("input, textarea, select") || target.isContentEditable))
      ) return;

      const text = event.clipboardData?.getData("text/plain").trim();
      if (!text) return;

      event.preventDefault();
      const paste = dialPaste(text);
      if (!paste) return;
      setDialInput(paste.value);
      if (paste.invalidAddress) notifyError(t("dialer.invalidSipAddress"));
    };

    window.addEventListener("paste", handlePaste);
    return () => window.removeEventListener("paste", handlePaste);
  }, [setDialInput, t]);

  // Keyboard input support
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      // Leave native shortcuts and editable controls to their own handlers.
      if (
        e.defaultPrevented || e.isComposing || e.metaKey || useVideoStore.getState().preview ||
        ((e.ctrlKey || e.altKey) && !["@", "[", "]"].includes(e.key)) ||
        (e.target instanceof HTMLElement &&
          (e.target.closest("input, textarea, select") || e.target.isContentEditable))
      ) {
        return;
      }

      const key = e.key;

      // Preserve punctuation, even in a partial address. Dropping a character
      // can silently change the destination. The dialer validates before calling.
      if (/^[!-~]$/.test(key) || (key === " " && /[a-z]/i.test(dialInput))) {
        e.preventDefault();
        appendDigit(key);
        return;
      }

      // Backspace
      if (key === "Backspace") {
        e.preventDefault();
        handleBackspace();
        return;
      }

      // Delete/Clear (clear all)
      if (key === "Delete" || key === "Escape") {
        clearDialInput();
        return;
      }

      // Enter to call
      if (key === "Enter" && dialInput.trim()) {
        e.preventDefault();
        if (!e.repeat) void handleCall();
        return;
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [appendDigit, handleBackspace, clearDialInput, dialInput, handleCall]);

  const allCountries = useMemo(() => {
    const all = getCountries();
    const sorted = [...popularCountries];
    all.forEach((c) => {
      if (!sorted.includes(c)) sorted.push(c);
    });
    return sorted;
  }, []);

  return (
    <Box
      sx={{
        // Key size follows the window: the keypad and the call button must
        // never be pushed below the bottom edge; the number area gives first.
        "--dial-key": "76px",
        "@media (max-height: 760px)": { "--dial-key": "68px" },
        "@media (max-height: 680px)": { "--dial-key": "60px" },
        height: "100%",
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "flex-end",
        px: 3,
        pb: 2,
        pt: 1,
        boxSizing: "border-box",
      }}
    >
      {/* Number display with country flag */}
      <Box
        sx={{
          flex: 1,
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          justifyContent: "flex-end",
          width: "100%",
          minHeight: 48,
          overflow: "visible",
          pb: 1,
        }}
      >
        {/* Country selector - hidden for extensions/short numbers */}
        {showCountrySelector && (
          countryPickerOpen ? (
            <Autocomplete
              open
              onClose={() => setCountryPickerOpen(false)}
              options={allCountries}
              value={defaultCountry}
              onChange={(_, newValue) => {
                if (newValue) setDefaultCountry(newValue);
                setCountryPickerOpen(false);
              }}
              disableClearable
              autoHighlight
              size="small"
              getOptionLabel={(option) => {
                const name = getCountryName(option);
                const code = getCountryCallingCode(option);
                return `${name} +${code}`;
              }}
              filterOptions={(options, { inputValue }) => {
                const search = inputValue.toLowerCase();
                return options.filter((option) => {
                  const name = getCountryName(option).toLowerCase();
                  const code = getCountryCallingCode(option);
                  return name.includes(search) || code.includes(search) || option.toLowerCase().includes(search);
                });
              }}
              renderOption={(props, option) => {
                const { key, ...rest } = props;
                return (
                  <Box
                    component="li"
                    key={key}
                    {...rest}
                    sx={{
                      display: "flex",
                      alignItems: "center",
                      gap: 1.5,
                      py: 1,
                    }}
                  >
                    <Typography sx={{ fontSize: "1.2rem" }}>
                      {getFlagEmoji(option)}
                    </Typography>
                    <Box sx={{ flex: 1 }}>
                      <Typography variant="body2" sx={{ fontWeight: option === defaultCountry ? 600 : 400 }}>
                        {getCountryName(option)}
                      </Typography>
                      <Typography variant="caption" color="text.secondary">
                        +{getCountryCallingCode(option)}
                      </Typography>
                    </Box>
                  </Box>
                );
              }}
              slots={{
                paper: (props) => (
                  <Paper {...props} sx={{ ...props.sx, borderRadius: "14px", mt: 0.5 }} />
                ),
                popper: (props) => (
                  <Popper {...props} placement="bottom-start" sx={{ width: 280, zIndex: 1300 }} />
                ),
              }}
              renderInput={(params) => (
                <TextField
                  {...params}
                  autoFocus
                  placeholder={t("dialer.searchCountry")}
                  slotProps={{
                    ...params.slotProps,
                    input: {
                      ...params.slotProps.input,
                      startAdornment: (
                        <Typography sx={{ fontSize: "1.2rem", ml: 0.5, mr: 0.5 }}>
                          {getFlagEmoji(defaultCountry)}
                        </Typography>
                      ),
                    },
                  }}
                  sx={{
                    width: 260,
                    "& .MuiOutlinedInput-root": {
                      borderRadius: "14px",
                    },
                  }}
                />
              )}
              sx={{ mb: 1 }}
            />
          ) : (
            <Box
              onClick={() => setCountryPickerOpen(true)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  setCountryPickerOpen(true);
                }
              }}
              role="button"
              tabIndex={0}
              aria-label={t("dialer.searchCountry")}
              sx={{
                display: "flex",
                alignItems: "center",
                gap: 0.5,
                cursor: "pointer",
                px: 1.5,
                py: 0.5,
                borderRadius: "12px",
                mb: 1,
                transition: "all 0.15s ease",
                "&:hover": {
                  bgcolor: alpha(theme.palette.primary.main, 0.08),
                },
              }}
            >
              <Typography sx={{ fontSize: "1.2rem" }}>
                {getFlagEmoji(displayCountry)}
              </Typography>
              <Typography
                variant="caption"
                sx={{ color: "text.secondary", fontWeight: 500 }}
              >
                +{getCountryCallingCode(displayCountry)}
              </Typography>
            </Box>
          )
        )}

        <Box
          sx={{
            position: "relative",
            width: "100%",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          {/* The number is updated in place. It used to be keyed on its value
              inside AnimatePresence mode="wait", which must finish the old
              element's exit before mounting the new one; two changes in the
              same tick (a click and a double-click on Delete) left the exit
              stuck and the display frozen on a stale number (#80). */}
          <Box sx={{ flex: 1, minWidth: 0, textAlign: "center" }}>
              <Box
                component="input"
                ref={numberRef}
                data-testid="dial-number"
                aria-label={t("dialer.enterNumber")}
                aria-invalid={!!error && !directUri}
                aria-describedby={hint ? "dial-hint" : undefined}
                placeholder={t("dialer.enterNumber")}
                autoComplete="off"
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                value={formattedNumber}
                onChange={(e) => setDialInput(e.target.value)}
                onFocus={() => setEditing(true)}
                onBlur={() => setEditing(false)}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing) return;
                  if (e.key === "Enter") {
                    e.preventDefault();
                    if (!e.repeat) void handleCall();
                  } else if (e.key === "Escape") {
                    clearDialInput();
                  }
                }}
                sx={{
                  width: "100%",
                  boxSizing: "border-box",
                  border: 0,
                  background: "transparent",
                  textAlign: "center",
                  borderRadius: 1,
                  "&:focus-visible": { outline: `1px solid ${alpha(theme.palette.primary.main, 0.45)}` },
                  "&::placeholder": { color: "text.secondary", fontSize: "clamp(13px, 4.5vw, 23px)" },
                  // Long addresses scroll once they reach the minimum size.
                  fontSize: "2.2rem",
                  fontWeight: 200,
                  fontFamily: '"Google Sans", sans-serif',
                  color: dialInput ? "text.primary" : "text.secondary",
                  letterSpacing: kind === "number" ? "0.04em" : "0",
                  px: 1,
                  whiteSpace: "nowrap",
                  overflowX: "auto",
                  overflowY: "hidden",
                  scrollbarWidth: "none",
                  "&::-webkit-scrollbar": { display: "none" },
                  maxWidth: "100%",
                }}
              />
          </Box>
          {matches.length > 0 && (
            <Box
              role="listbox"
              aria-label={t("dialer.matches")}
              sx={{
                // Floats under the number, over the keypad: picking a contact
                // is the whole point of typing a name, and the keys below are
                // not needed until it is dismissed.
                position: "absolute",
                top: "100%",
                left: 8,
                right: 8,
                zIndex: 3,
                mt: 0.5,
                borderRadius: "14px",
                bgcolor: "background.paper",
                border: `1px solid ${alpha(theme.palette.divider, 0.3)}`,
                boxShadow: `0 8px 24px ${alpha("#000", theme.palette.mode === "dark" ? 0.5 : 0.15)}`,
                overflow: "hidden",
              }}
            >
              {matches.map((contact, i) => (
                <Box
                  key={contact.id}
                  role="option"
                  aria-selected={typingName && i === 0}
                  tabIndex={0}
                  onClick={() => void callContact(contact)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      void callContact(contact);
                    }
                  }}
                  sx={{
                    display: "flex",
                    alignItems: "center",
                    gap: 1.25,
                    px: 1.5,
                    py: 0.75,
                    cursor: "pointer",
                    bgcolor: typingName && i === 0 ? alpha(theme.palette.primary.main, 0.1) : "transparent",
                    "&:hover": { bgcolor: alpha(theme.palette.primary.main, 0.14) },
                  }}
                >
                  <Box
                    sx={{
                      width: 30,
                      height: 30,
                      borderRadius: "50%",
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "center",
                      bgcolor: alpha(theme.palette.primary.main, 0.14),
                      color: "primary.main",
                      fontSize: "0.75rem",
                      fontWeight: 600,
                      flexShrink: 0,
                    }}
                  >
                    {contact.name.substring(0, 2).toUpperCase()}
                  </Box>
                  <Box sx={{ minWidth: 0, textAlign: "left" }}>
                    <Typography variant="body2" noWrap sx={{ fontWeight: 500 }}>
                      {contact.name}
                    </Typography>
                    <Typography variant="caption" noWrap sx={{ color: "text.secondary", display: "block" }}>
                      {contactLine(contact, activeAccount?.domain ?? "", defaultCountry)}
                    </Typography>
                  </Box>
                </Box>
              ))}
            </Box>
          )}

          {/* A fixed slot at the end of the row, so the button sits beside the number and never over it. */}
          <Box sx={{ width: dialInput ? 32 : 0, flexShrink: 0, display: "flex", justifyContent: "center", order: 2 }}>
            <AnimatePresence>
              {dialInput && (
                <motion.div
                  initial={{ opacity: 0, scale: 0.7 }}
                  animate={{ opacity: 1, scale: 1 }}
                  exit={{ opacity: 0, scale: 0.7 }}
                  transition={{ duration: 0.15 }}
                  style={{ display: "flex" }}
                >
                  <Tooltip title={t("dialer.clearAll", "Clear")}>
                    <IconButton
                      onClick={clearDialInput}
                      size="small"
                      aria-label={t("dialer.clearAll", "Clear")}
                      sx={{
                        color: "text.secondary",
                        p: 0.5,
                        "&:hover": {
                          color: "text.primary",
                          bgcolor: alpha(theme.palette.text.secondary, 0.08),
                        },
                      }}
                    >
                      <CancelRoundedIcon sx={{ fontSize: 20 }} />
                    </IconButton>
                  </Tooltip>
                </motion.div>
              )}
            </AnimatePresence>
          </Box>
          {/* Mirrors the slot so the number stays centred. */}
          <Box sx={{ width: dialInput ? 32 : 0, flexShrink: 0, order: -1 }} />
        </Box>
        {/* Under the row, not inside the number's column: with it inside, the
            clear button was centred on number plus hint and sat below the
            number's own centre line. */}
        {hint && (
          <Box
            id="dial-hint"
            data-testid="dial-hint"
            sx={{ mt: 0.25, fontSize: "0.8rem", color: error && !directUri ? "error.main" : "text.secondary", opacity: 0.8, letterSpacing: "0.02em", textAlign: "center" }}
          >
            {hint}
          </Box>
        )}
      </Box>

      {/* Keypad grid */}
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: "repeat(3, var(--dial-key))",
          gap: 1.5,
          justifyContent: "center",
          mb: 2,
          flexShrink: 0,
        }}
      >
        {keys.map(({ digit, letters }) => (
          <DialerButton
            key={digit}
            digit={digit}
            letters={letters || undefined}
            onPress={appendDigit}
            onLongPress={digit === "0" ? () => appendDigit("+") : undefined}
          />
        ))}
      </Box>

      {/* Call / backspace row */}
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: directUri
            ? (videoAvailable ? "minmax(0, 1fr) 44px 44px" : "minmax(0, 1fr) 48px")
            : (videoAvailable ? "48px 1fr 48px 48px" : "48px 1fr 48px"),
          alignItems: "center",
          justifyItems: "center",
          width: directUri ? "min(100%, 352px)" : 260,
        }}
      >
        {directUri ? (
          <Box
            sx={{
              width: "100%", display: "grid", gridTemplateColumns: "1fr 1fr", gap: 1,
              ...(videoAvailable && { "@media (max-width: 440px)": { "& .MuiButton-startIcon": { display: "none" } } }),
            }}
            onKeyDown={(e) => {
              // Let an explicitly focused button handle Enter or Space once.
              if (e.key === "Enter" || e.key === " ") e.stopPropagation();
            }}
          >
            <Button
              variant="contained"
              disabled={!canCall || !activeAccount}
              onClick={() => void handleCall()}
              startIcon={<CallIcon />}
              sx={{ minWidth: 0, px: 0.5, height: 52, borderRadius: "16px", textTransform: "none" }}
            >
              {t("dialer.provider")}
            </Button>
            <Button
              variant="outlined"
              onClick={() => void callDirect()}
              startIcon={<PublicIcon />}
              sx={{ minWidth: 0, px: 0.5, height: 52, borderRadius: "16px", textTransform: "none" }}
            >
              {t("dialer.direct")}
            </Button>
          </Box>
        ) : (
          <>
            {/* Call from another of the user's devices (needs a PBX session) */}
            <Box>
              {kind === "number" && activeAccount && (
                <CallFromDeviceMenu
                  target={dialUri(dialInput, activeAccount, defaultCountry)}
                  size="medium"
                />
              )}
            </Box>

            {/* Call FAB */}
            <motion.div whileTap={{ scale: 0.88 }} whileHover={{ scale: 1.04 }}>
              <IconButton
                onClick={handleCall}
                disabled={!canCall || !activeAccount}
                aria-label={t("dialer.call")}
                sx={{
                  width: 64,
                  height: 64,
                  borderRadius: "22px",
                  bgcolor: "primary.main",
                  color: "primary.contrastText",
                  boxShadow: canCall
                    ? `0 6px 24px ${alpha(theme.palette.primary.main, 0.4)}`
                    : "none",
                  transition: "all 0.2s ease",
                  "&:hover": { bgcolor: "primary.dark" },
                  "&.Mui-disabled": {
                    bgcolor: alpha(theme.palette.primary.main, 0.3),
                    color: alpha(theme.palette.primary.contrastText, 0.5),
                  },
                }}
              >
                <CallIcon sx={{ fontSize: 28 }} />
              </IconButton>
            </motion.div>
          </>
        )}

        {videoAvailable && (
          <Tooltip title={t("video.call")}>
            <IconButton
              aria-label={t("video.call")} color="primary" onClick={previewVideo}
              onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") e.stopPropagation(); }}
              sx={{
                width: 40, height: 44, borderRadius: "14px",
                bgcolor: alpha(theme.palette.primary.main, 0.09),
              }}
            >
              <VideocamOutlinedIcon />
            </IconButton>
          </Tooltip>
        )}
        {/* Backspace */}
        <motion.div
          animate={{ opacity: dialInput ? 1 : 0 }}
          transition={{ duration: 0.15 }}
        >
          <Tooltip title={t("dialer.backspaceHold", "Delete (hold to clear)")}>
            <span>
              <IconButton
                onClick={handleBackspace}
                onMouseDown={startHoldToClear}
                onMouseUp={stopHoldToClear}
                onMouseLeave={stopHoldToClear}
                onTouchStart={startHoldToClear}
                onTouchEnd={stopHoldToClear}
                onTouchCancel={stopHoldToClear}
                disabled={!dialInput}
                tabIndex={dialInput ? 0 : -1}
                aria-label={t("dialer.backspaceHold", "Delete (hold to clear)")}
                sx={{
                  width: 48,
                  height: 48,
                  borderRadius: "14px",
                  color: "text.secondary",
                  "&:hover": {
                    bgcolor: alpha(theme.palette.text.secondary, 0.08),
                  },
                }}
              >
                <BackspaceOutlinedIcon sx={{ fontSize: 20 }} />
              </IconButton>
            </span>
          </Tooltip>
        </motion.div>
      </Box>
    </Box>
  );
}
