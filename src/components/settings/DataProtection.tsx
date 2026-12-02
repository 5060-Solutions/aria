import { useCallback, useEffect, useState } from "react";
import {
  Alert,
  AlertTitle,
  Box,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogContentText,
  DialogTitle,
} from "@mui/material";
import { useTranslation } from "react-i18next";
import { checkAtRest, startFresh, tryAgain } from "../../utils/atRestRecovery";
import { asProblem, type AtRestProblem } from "../../utils/secureStorage";
import { errorText, notifyError, useToastStore } from "../../stores/toastStore";
import { log } from "../../utils/log";

/**
 * Shown in Settings only while protected data cannot be opened or saved.
 *
 * It says what happened and what the choices are. A keychain that is only
 * locked is retried (here, and automatically in the background). When the key
 * is gone, or data does not open under the current one, "Start fresh" moves
 * that data aside, never deleting it, and continues with a new key.
 */
export function DataProtection() {
  const { t } = useTranslation();
  const [problem, setProblem] = useState<AtRestProblem | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(async () => {
    try {
      setProblem(await checkAtRest());
    } catch (e) {
      log.warn("[at-rest] status check failed:", e);
    }
  }, []);

  useEffect(() => {
    let live = true;
    checkAtRest()
      .then((p) => {
        if (live) setProblem(p);
      })
      .catch((e) => log.warn("[at-rest] status check failed:", e));
    return () => {
      live = false;
    };
  }, []);

  if (!problem) return null;

  const locked = problem.code === "keyUnavailable";
  const body =
    problem.code === "keyLost"
      ? t("security.recoveryKeyLost")
      : problem.code === "corrupt"
        ? t("security.recoveryCorrupt")
        : locked
          ? t("security.recoveryLocked")
          : t("security.saveFailed");

  const retry = async () => {
    setBusy(true);
    try {
      const next = await tryAgain();
      setProblem(next);
      if (next) notifyError(t("security.stillUnavailable"));
    } catch (e) {
      notifyError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const fresh = async () => {
    setConfirming(false);
    setBusy(true);
    try {
      await startFresh();
      useToastStore.getState().show(t("security.freshDone"), "success");
      await refresh();
    } catch (e) {
      notifyError(t("security.freshFailed", { error: asProblem(e).message }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Box sx={{ px: 1.5, pb: 1.5 }}>
      <Alert
        severity={locked ? "warning" : "error"}
        role="alert"
        action={
          <Box sx={{ display: "flex", gap: 1, alignItems: "center" }}>
            <Button color="inherit" size="small" disabled={busy} onClick={() => void retry()}>
              {t("security.tryAgain")}
            </Button>
            {!locked && (
              <Button color="inherit" size="small" variant="outlined" disabled={busy} onClick={() => setConfirming(true)}>
                {t("security.startFresh")}
              </Button>
            )}
          </Box>
        }
      >
        <AlertTitle>{t("security.recoveryTitle")}</AlertTitle>
        {body}
      </Alert>

      <Dialog open={confirming} onClose={() => setConfirming(false)} aria-labelledby="start-fresh-title">
        <DialogTitle id="start-fresh-title">{t("security.confirmTitle")}</DialogTitle>
        <DialogContent>
          <DialogContentText>{t("security.confirmBody")}</DialogContentText>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setConfirming(false)}>{t("common.cancel")}</Button>
          <Button onClick={() => void fresh()} color="error">
            {t("security.startFresh")}
          </Button>
        </DialogActions>
      </Dialog>
    </Box>
  );
}
