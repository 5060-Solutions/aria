import { useEffect, useRef, useState } from "react";
import { Box, Tooltip, Typography } from "@mui/material";
import VideocamOffOutlinedIcon from "@mui/icons-material/VideocamOffOutlined";
import { useTranslation } from "react-i18next";
import { useVideoStatus, useVideoStore } from "./camera";
import { receiveVideo, type Codec } from "./codec";

export function LocalVideo({ stream }: { stream: MediaStream }) {
  const video = useRef<HTMLVideoElement>(null);
  const { t } = useTranslation();
  useEffect(() => {
    const element = video.current;
    if (!element) return;
    element.srcObject = stream;
    return () => { element.srcObject = null; };
  }, [stream]);
  return (
    <video
      aria-label={t("video.preview")}
      autoPlay muted playsInline ref={video}
      style={{ display: "block", width: "100%", height: "100%", objectFit: "cover", transform: "scaleX(-1)" }}
    />
  );
}

function RemoteVideo({ callId, session, codec }: { callId: string; session: number; codec: Codec }) {
  const { t } = useTranslation();
  const ref = useRef<HTMLCanvasElement>(null);
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    if (ref.current) return receiveVideo(ref.current, codec, { callId, session }, setSeen);
  }, [callId, session, codec]);
  return (
    <>
      <canvas
        ref={ref} aria-label={t("video.remote")} width={640} height={360}
        style={{ display: "block", width: "100%", height: "100%", objectFit: "contain", opacity: seen ? 1 : 0 }}
      />
      {!seen && (
        <Box sx={{
          position: "absolute", inset: 0, display: "grid", placeContent: "center", justifyItems: "center", gap: 0.5,
          "@container (max-height: 144px)": { "& svg": { display: "none" } },
        }}>
          <VideocamOffOutlinedIcon />
          <Typography variant="caption">{t("video.waiting")}</Typography>
        </Box>
      )}
    </>
  );
}

export function VideoView({ callId }: { callId: string }) {
  const { t } = useTranslation();
  const status = useVideoStatus(callId);
  const stream = useVideoStore((s) => s.owner === callId ? s.stream : null);
  const receiving = !!(status?.session && status.canReceive && status.codec);
  if (status?.paused || (!receiving && !stream)) return null;
  return (
    <Box sx={{
      // Leave room for captions even with a device handoff banner.
      containerType: "size", minHeight: 84, position: "relative", overflow: "hidden", width: "100%", flex: "1 1 0",
      borderRadius: "16px", bgcolor: "#10151b", color: "#e1eaf4", maxHeight: "52vh",
    }}>
      {receiving && status?.session && status.codec && (
        <RemoteVideo key={status.session} callId={callId} session={status.session} codec={status.codec} />
      )}
      {stream && (
        <Box sx={receiving ? {
          position: "absolute", right: 8, bottom: 8, width: "29%", maxWidth: 168,
          "@supports (height: 1cqh)": { width: "min(29%, 55cqh)" },
          aspectRatio: "16 / 9", border: "1px solid #ffffff88", borderRadius: "9px", overflow: "hidden",
          boxShadow: "0 2px 12px #0008",
        } : { width: "100%", height: "100%", "& video": { objectFit: "contain !important" } }}>
          <LocalVideo stream={stream} />
        </Box>
      )}
      <Tooltip title={status?.stats && status.session
        ? t("video.stats", { lost: status.stats.lost, jitter: Math.round(status.stats.jitterMs) }) : ""}>
        <Typography variant="caption" sx={{
          position: "absolute", left: 8, top: 8, bgcolor: "#081018c9", color: "#fff",
          borderRadius: "6px", fontSize: "0.68rem", lineHeight: 1.6, px: 0.9,
        }}>
          {status?.session && status.codec
            ? (status.codec === "h264" ? "H.264" : "VP8") + (status.encrypted ? " · SRTP" : " · RTP")
            : t("video.localOnly")}
        </Typography>
      </Tooltip>
    </Box>
  );
}
