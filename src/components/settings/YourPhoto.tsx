import { useRef, useState } from "react";
import {
  Box, Button, CircularProgress, Dialog, DialogActions, DialogContent, DialogTitle,
  IconButton, Tooltip, Typography, alpha,
} from "@mui/material";
import CameraAltOutlinedIcon from "@mui/icons-material/CameraAltOutlined";
import PersonIcon from "@mui/icons-material/Person";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { useDirectoryStore } from "../../stores/directoryStore";
import { useAccountDirectory, useActiveMailbox } from "../../hooks/useDirectory";
import { callerInitials } from "../../utils/callerAvatar";
import { ownEntry, photoProblem, PHOTO_TYPES } from "../../utils/directory";
import { errorText } from "../../stores/toastStore";
import { DirectoryAvatar } from "../contacts/DirectoryAvatar";

/** A single profile image. Editing is available only on the active account
 * and only after its company directory has loaded. */
export function YourPhoto({ editable = false }: { editable?: boolean }) {
  const { t } = useTranslation();
  const mailbox = useActiveMailbox();
  const account = useAppStore((s) => s.accounts.find((a) => a.id === s.activeAccountId));
  const directory = useAccountDirectory();
  const uploadPhoto = useDirectoryStore((s) => s.uploadPhoto);
  const removePhoto = useDirectoryStore((s) => s.removePhoto);
  const input = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const me = mailbox && account && directory?.status === "ready"
    ? ownEntry(directory.people, account.username, directory.ownExtensionId) : null;
  const avatar = (size: number) => (
    <DirectoryAvatar
      person={me}
      accountId={account?.id}
      size={size > 48 ? 192 : 96}
      alt={t("yourPhoto.title")}
      sx={{
        width: size, height: size, fontSize: size * 0.39, fontWeight: 600,
        bgcolor: (theme) => alpha(theme.palette.primary.main, 0.14), color: "primary.main",
      }}
    >
      {callerInitials(account?.displayName) ?? <PersonIcon />}
    </DirectoryAvatar>
  );
  if (!editable || !mailbox || !account || directory?.status !== "ready") return avatar(36);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
      setOpen(false);
    } catch (e) {
      setError(t("yourPhoto.failed", { error: errorText(e) }));
    } finally {
      setBusy(false);
    }
  };

  const picked = (file: File | undefined) => {
    if (input.current) input.current.value = "";
    if (!file) return;
    const problem = photoProblem(file);
    if (problem) {
      setError(problem === "type" ? t("yourPhoto.wrongType") : t("yourPhoto.tooLarge"));
      return;
    }
    void run(() => uploadPhoto(mailbox, file));
  };

  return (
    <>
      <Box sx={{ position: "relative", p: 0.25 }}>
        {avatar(40)}
        <Tooltip title={t("settings.menu.editPhoto")}>
          <IconButton
            aria-label={t("settings.menu.editPhoto")}
            onClick={() => { setError(null); setOpen(true); }}
            sx={{ position: "absolute", inset: 0 }}
          >
            <CameraAltOutlinedIcon sx={{
              position: "absolute", bottom: 0, right: 0, p: "3px", fontSize: 19, borderRadius: "50%",
              bgcolor: "primary.main", color: "primary.contrastText",
            }} />
          </IconButton>
        </Tooltip>
      </Box>
      <Dialog open={open} onClose={() => !busy && setOpen(false)} aria-labelledby="your-photo-title">
        <DialogTitle id="your-photo-title">{t("yourPhoto.title")}</DialogTitle>
        <DialogContent sx={{ display: "flex", alignItems: "center", gap: 2, flexDirection: "column" }}>
          {avatar(88)}
          <Typography variant="body2" color="text.secondary">{t("yourPhoto.hint")}</Typography>
          {error && <Typography role="alert" color="error" variant="body2">{error}</Typography>}
          <input ref={input} type="file" accept={PHOTO_TYPES.join(",")} hidden
            aria-labelledby="your-photo-title" onChange={(e) => picked(e.target.files?.[0])} />
          <Box sx={{ display: "flex", alignItems: "center", gap: 1, flexWrap: "wrap" }}>
            <Button variant="outlined" disabled={busy} onClick={() => input.current?.click()} sx={{ px: 2, py: 0.75 }}>
              {me?.photo ? t("yourPhoto.change") : t("yourPhoto.upload")}
            </Button>
            {me?.photo && (
              <Button color="error" disabled={busy} onClick={() => void run(() => removePhoto(mailbox))}
                sx={{ px: 1.5, py: 0.75 }}>{t("yourPhoto.remove")}</Button>
            )}
            {busy && <CircularProgress size={18} aria-label={t("yourPhoto.saving")} />}
          </Box>
        </DialogContent>
        <DialogActions>
          <Button disabled={busy} onClick={() => setOpen(false)}>{t("common.close")}</Button>
        </DialogActions>
      </Dialog>
    </>
  );
}
