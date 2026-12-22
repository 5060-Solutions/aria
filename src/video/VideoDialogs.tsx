import { Box, Button, Dialog, DialogActions, DialogContent, DialogTitle, MenuItem, TextField, Typography } from "@mui/material";
import VideocamOutlinedIcon from "@mui/icons-material/VideocamOutlined";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { placeCall } from "../hooks/useSip";
import { useCallerDisplay } from "../hooks/useCallerDisplay";
import { useAppStore } from "../stores/appStore";
import { useAppLockStore } from "../stores/appLockStore";
import { notifyError } from "../stores/toastStore";
import { directTarget } from "../utils/directSip";
import { dialUri } from "../utils/sipUri";
import { useVideoStore, openPreview, confirmPreview, stopCamera, useVideoStatus, type Preview } from "./camera";
import { LocalVideo } from "./VideoView";

async function confirm(preview: Preview, direct = false) {
  const state = useAppStore.getState();
  if (useAppLockStore.getState().locked || !state.videoEnabled) return stopCamera();
  const callId = preview.action === "dial" ? crypto.randomUUID() : preview.callId;
  const active = state.activeCall;
  if (preview.action === "dial") {
    const account = state.accounts.find((a) => a.id === state.activeAccountId);
    if (state.dialInput !== preview.input || state.activeAccountId !== preview.accountId ||
        (direct ? !preview.direct || directTarget(preview.input, state.directSipEnabled) !== preview.direct :
          !account || !preview.provider || dialUri(preview.input, account, state.defaultCountry) !== preview.provider)) {
      return stopCamera();
    }
  } else if (!active || callId !== active.id || active.held ||
      active.state !== (preview.action === "answer" ? "incoming" : "connected")) {
    return stopCamera();
  }
  const activate = confirmPreview(preview, callId);
  if (!activate) return;
  try {
    switch (preview.action) {
      case "dial": {
        const uri = direct ? preview.direct : preview.provider;
        if (!uri) return stopCamera();
        await placeCall({
          uri, accountId: preview.accountId ?? "direct", remoteName: preview.name,
        }, { direct, videoId: callId });
        break;
      }
      case "answer":
        await invoke("sip_video_answer", { callId });
        break;
      case "request":
        await invoke("sip_video_request", { callId });
        break;
      case "respond":
        await invoke("sip_video_respond", { callId, requestId: preview.requestId, accept: true });
        break;
      case "resume":
        break;
    }
    activate();
  } catch (e) {
    stopCamera(callId);
    throw e;
  }
}

function PreviewDialog({ preview }: { preview: Preview }) {
  const { t } = useTranslation();
  const { devices, stream, error } = useVideoStore();
  const device = stream?.getVideoTracks()[0]?.getSettings().deviceId;
  const attempt = (direct = false) => {
    void confirm(preview, direct).catch(() => {
      if (preview.action !== "dial") notifyError(t("video.unavailable"));
    });
  };
  return (
    <Dialog open fullWidth maxWidth="xs" onClose={() => stopCamera()} aria-labelledby="video-preview-title">
      <DialogTitle id="video-preview-title">{t("video.preview")}</DialogTitle>
      <DialogContent>
        <Box sx={{
          display: "grid", placeItems: "center", width: "100%", aspectRatio: "16 / 9",
          borderRadius: "14px", bgcolor: "#10151b", color: "#fff", overflow: "hidden",
        }}>
          {stream ? <LocalVideo stream={stream} /> : (
            <Typography role="status" variant="body2" sx={{ p: 2 }}>
              {t(error ? "video.permission" : "common.loading")}
            </Typography>
          )}
        </Box>
        {stream && devices.length > 0 && (
          <TextField
            fullWidth select label={t("video.camera")} size="small" sx={{ mt: 2 }}
            value={devices.some((d) => d.deviceId === device) ? device : ""}
            onChange={(e) => void openPreview(preview, e.target.value)}
          >
            {devices.map((d, i) => (
              <MenuItem key={d.deviceId} value={d.deviceId}>{d.label || t("video.camera") + " " + (i + 1)}</MenuItem>
            ))}
          </TextField>
        )}
        {preview.action === "dial" && (
          <Typography variant="body2" sx={{ fontWeight: 600, overflowWrap: "anywhere", mt: 1.5 }}>
            {preview.provider ?? preview.direct}
          </Typography>
        )}
        <Typography variant="body2" color="text.secondary" sx={{ mt: 1.5 }}>
          {t("video.consent")}
        </Typography>
      </DialogContent>
      <DialogActions sx={{ flexDirection: "column", gap: 0.75, px: 3, pb: 2 }} disableSpacing>
        {error ? (
          <Button fullWidth variant="outlined" onClick={() => void openPreview(preview)}>{t("video.retry")}</Button>
        ) : (
          <>
            {(preview.action !== "dial" || preview.provider) && (
              <Button variant="contained" fullWidth startIcon={<VideocamOutlinedIcon />} disabled={!stream} onClick={() => attempt()}>
                {t(preview.action === "dial" ? "video.provider" : preview.action === "answer" ? "video.answer" :
                  preview.action === "request" ? "video.request" : "video.share")}
              </Button>
            )}
            {preview.action === "dial" && preview.direct && (
              <Button fullWidth variant="outlined" startIcon={<VideocamOutlinedIcon />} disabled={!stream} onClick={() => attempt(true)}>
                {t("video.direct")}
              </Button>
            )}
          </>
        )}
        <Button fullWidth onClick={() => stopCamera()}>{t("common.cancel")}</Button>
      </DialogActions>
    </Dialog>
  );
}

export function VideoDialogs() {
  const { t } = useTranslation();
  const active = useAppStore((s) => s.activeCall);
  const locked = useAppLockStore((s) => s.locked);
  const status = useVideoStatus(active?.id);
  const who = useCallerDisplay(active);
  const preview = useVideoStore((s) => s.preview);
  const owner = useVideoStore((s) => s.owner);
  if (locked) return null;
  if (preview) return <PreviewDialog preview={preview} />;
  const requestId = status?.requestId;
  if (owner || !active || !who || !status?.requested || requestId == null || active.state !== "connected" || active.held) return null;
  const callId = active.id;
  const decline = () => {
    void invoke("sip_video_respond", { callId, requestId, accept: false }).catch(() => {});
  };
  return (
    <Dialog open fullWidth maxWidth="xs" onClose={decline} aria-labelledby="video-request-title">
      <DialogTitle id="video-request-title">{t("video.incoming")}</DialogTitle>
      <DialogContent>
        <Typography sx={{ overflowWrap: "anywhere" }}>{who.primary}</Typography>
        {who.secondary && <Typography variant="body2" sx={{ overflowWrap: "anywhere" }}>{who.secondary}</Typography>}
        <Typography variant="body2" color="text.secondary" sx={{ mt: 1 }}>{t("video.hint")}</Typography>
      </DialogContent>
      <DialogActions sx={{ flexWrap: "wrap", gap: 1, p: 2 }}>
        <Button onClick={decline}>{t("video.keepAudio")}</Button>
        <Button variant="contained" onClick={() => void openPreview({ action: "respond", callId, requestId })}>
          {t("video.preview")}
        </Button>
      </DialogActions>
    </Dialog>
  );
}
