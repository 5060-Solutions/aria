import { useEffect, useState } from "react";
import { Box, Chip, Switch, Typography } from "@mui/material";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { APP_LOCK_IDLE_CHOICES } from "../../utils/appLock";

/** What the OS can offer for the lock, as the backend reports it. */
type Availability = { kind: "available"; method: string } | { kind: "unavailable"; reason: string };

/**
 * The app lock's switch and idle time, in Settings. Off by default. The switch
 * is only live where the OS can prompt for the user; elsewhere it says so.
 */
export function AppLockSetting() {
  const { t } = useTranslation();
  const enabled = useAppStore((s) => s.appLockEnabled);
  const idleMinutes = useAppStore((s) => s.appLockIdleMinutes);
  const setEnabled = useAppStore((s) => s.setAppLockEnabled);
  const setIdleMinutes = useAppStore((s) => s.setAppLockIdleMinutes);
  const [availability, setAvailability] = useState<Availability | null>(null);

  useEffect(() => {
    let cancelled = false;
    invoke<Availability>("app_lock_availability")
      .then((a) => !cancelled && setAvailability(a))
      .catch(() => !cancelled && setAvailability({ kind: "unavailable", reason: "" }));
    return () => {
      cancelled = true;
    };
  }, []);

  const available = availability?.kind === "available";
  const caption = !availability
    ? t("settings.appLock.checking")
    : available
      ? t("settings.appLock.hint")
      : t("settings.appLock.unavailable");

  return (
    <Box sx={{ py: 1 }}>
      <Box sx={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <Box>
          <Typography variant="body2">{t("settings.appLock.title")}</Typography>
          <Typography variant="caption" sx={{ color: "text.secondary" }}>
            {caption}
          </Typography>
        </Box>
        <Switch
          checked={enabled}
          disabled={!available && !enabled}
          onChange={(e) => setEnabled(e.target.checked)}
          size="small"
          slotProps={{ input: { "aria-label": t("settings.appLock.title") } as React.InputHTMLAttributes<HTMLInputElement> }}
        />
      </Box>
      {enabled && (
        <Box sx={{ mt: 1, display: "flex", alignItems: "center", gap: 1, flexWrap: "wrap" }}>
          <Typography variant="caption" sx={{ color: "text.secondary" }}>
            {t("settings.appLock.idleLabel")}
          </Typography>
          {APP_LOCK_IDLE_CHOICES.map((minutes) => (
            <Chip
              key={minutes}
              size="small"
              label={t("settings.appLock.idle", { minutes })}
              onClick={() => setIdleMinutes(minutes)}
              color={idleMinutes === minutes ? "primary" : "default"}
              variant={idleMinutes === minutes ? "filled" : "outlined"}
              sx={{ borderRadius: "8px", cursor: "pointer" }}
            />
          ))}
        </Box>
      )}
    </Box>
  );
}
