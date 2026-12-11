import { useRef, useState } from "react";
import { Box, Button, CircularProgress, Typography, alpha, useTheme } from "@mui/material";
import PersonIcon from "@mui/icons-material/Person";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/appStore";
import { useDirectoryStore } from "../../stores/directoryStore";
import { useAccountDirectory, useActiveMailbox } from "../../hooks/useDirectory";
import { ownEntry, photoProblem, PHOTO_TYPES } from "../../utils/directory";
import { errorText } from "../../stores/toastStore";
import { DirectoryAvatar } from "../contacts/DirectoryAvatar";

/**
 * The signed-in user's photo in the company directory: what coworkers see
 * when this extension calls them. Shown only when the PBX has a directory.
 */
export function YourPhoto() {
  const { t } = useTranslation();
  const theme = useTheme();
  const mailbox = useActiveMailbox();
  const account = useAppStore((s) => s.accounts.find((a) => a.id === s.activeAccountId));
  const directory = useAccountDirectory();
  const uploadPhoto = useDirectoryStore((s) => s.uploadPhoto);
  const removePhoto = useDirectoryStore((s) => s.removePhoto);
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!mailbox || !account || directory?.status !== "ready") return null;
  const me = ownEntry(directory.people, account.username, directory.ownExtensionId);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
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
    <Box
      sx={{
        mx: 0.5,
        mb: 1,
        p: 1.5,
        borderRadius: "16px",
        border: `1px solid ${alpha(theme.palette.divider, 0.12)}`,
        display: "flex",
        alignItems: "flex-start",
        gap: 1.5,
      }}
    >
      <DirectoryAvatar
        person={me}
        size={192}
        alt={t("yourPhoto.title")}
        sx={{ width: 48, height: 48, bgcolor: alpha(theme.palette.primary.main, 0.12), color: "primary.main" }}
      >
        <PersonIcon />
      </DirectoryAvatar>
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography id="your-photo-title" variant="body2" sx={{ fontWeight: 500 }}>
          {t("yourPhoto.title")}
        </Typography>
        <Typography
          variant="caption"
          role={error ? "alert" : undefined}
          sx={{ color: error ? "error.main" : "text.secondary", display: "block", lineHeight: 1.3 }}
        >
          {error ?? t("yourPhoto.hint")}
        </Typography>
        <Box sx={{ display: "flex", alignItems: "center", gap: 1, mt: 1 }}>
          <input
            ref={input}
            type="file"
            accept={PHOTO_TYPES.join(",")}
            hidden
            aria-labelledby="your-photo-title"
            onChange={(e) => picked(e.target.files?.[0])}
          />
          <Button
            size="small"
            variant="outlined"
            disabled={busy}
            onClick={() => input.current?.click()}
            sx={{ textTransform: "none", borderRadius: "10px", flexShrink: 0 }}
          >
            {me?.photo ? t("yourPhoto.change") : t("yourPhoto.upload")}
          </Button>
          {me?.photo && (
            <Button
              size="small"
              color="error"
              disabled={busy}
              onClick={() => void run(() => removePhoto(mailbox))}
              sx={{ textTransform: "none", borderRadius: "10px", flexShrink: 0 }}
            >
              {t("yourPhoto.remove")}
            </Button>
          )}
          {busy && <CircularProgress size={18} aria-label={t("yourPhoto.saving")} />}
        </Box>
      </Box>
    </Box>
  );
}
