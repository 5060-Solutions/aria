import { Box, CircularProgress, IconButton, Typography, alpha } from "@mui/material";
import CloseIcon from "@mui/icons-material/Close";
import { useTranslation } from "react-i18next";
import { useCallFromDeviceStore } from "../../stores/callFromDeviceStore";
import { originateStatusKey } from "../../utils/callFromDevice";

/** "Calling <number> from <device>..." while the PBX has another device place a call. */
export function CallFromDeviceBanner() {
  const { t } = useTranslation();
  const progress = useCallFromDeviceStore((s) => s.progress);
  const dismiss = useCallFromDeviceStore((s) => s.dismiss);
  if (!progress) return null;
  const device = progress.device || t("callMove.anotherDevice");
  return (
    <Box
      role="status"
      sx={{
        display: "flex",
        alignItems: "center",
        gap: 1.5,
        px: 2,
        py: 0.75,
        minHeight: 44,
        borderBottom: "1px solid",
        borderColor: "divider",
        bgcolor: (th) => alpha(th.palette.primary.main, 0.08),
      }}
    >
      <CircularProgress size={16} aria-hidden />
      <Typography variant="body2" sx={{ flex: 1, minWidth: 0 }} noWrap>
        {t("callFromDevice.calling", { to: progress.destination, device })}
        {" · "}
        {t(originateStatusKey(progress.status), { device })}
      </Typography>
      <IconButton size="small" aria-label={t("callFromDevice.dismiss")} onClick={dismiss}>
        <CloseIcon sx={{ fontSize: 18 }} />
      </IconButton>
    </Box>
  );
}
