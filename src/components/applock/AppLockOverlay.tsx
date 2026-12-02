import { useState } from "react";
import { Box, Button, Paper, Typography } from "@mui/material";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useAppLockStore } from "../../stores/appLockStore";
import { log } from "../../utils/log";
import { unlockErrorKey } from "../../utils/appLock";

/**
 * Covers the app while it is locked, so recordings, transcripts, message
 * threads and their previews are not readable until the user passes the OS
 * check. The blur keeps what is behind it from being read at a glance.
 */
export function AppLockOverlay() {
  const { t } = useTranslation();
  const locked = useAppLockStore((s) => s.locked);
  const [error, setError] = useState<string | null>(null);

  if (!locked) return null;

  const unlock = async () => {
    setError(null);
    try {
      const passed = await invoke<boolean>("app_lock_unlock", { reason: t("settings.appLock.prompt") });
      if (passed) useAppLockStore.getState().unlock();
    } catch (e) {
      log.error("[appLock] unlock failed:", e);
      setError(t(unlockErrorKey(e)));
    }
  };

  return (
    <Box
      role="dialog"
      aria-modal="true"
      aria-label={t("settings.appLock.lockedTitle")}
      sx={{
        position: "fixed",
        inset: 0,
        zIndex: (theme) => theme.zIndex.modal + 1,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        p: 2,
        backgroundColor: "background.default",
        opacity: 0.94,
        backdropFilter: "blur(24px)",
        WebkitBackdropFilter: "blur(24px)",
      }}
    >
      <Paper elevation={3} sx={{ p: 3, maxWidth: 360, width: "100%", textAlign: "center" }}>
        <Typography variant="h6" sx={{ fontWeight: 600, mb: 1 }}>
          {t("settings.appLock.lockedTitle")}
        </Typography>
        <Typography variant="body2" sx={{ color: "text.secondary", mb: 2 }}>
          {t("settings.appLock.lockedBody")}
        </Typography>
        <Button variant="contained" onClick={unlock} fullWidth>
          {t("settings.appLock.unlock")}
        </Button>
        {error && (
          <Typography variant="caption" role="alert" sx={{ color: "error.main", mt: 1, display: "block" }}>
            {error}
          </Typography>
        )}
      </Paper>
    </Box>
  );
}
