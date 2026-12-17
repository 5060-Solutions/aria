//! A private transport for one negotiated video track. No camera, renderer,
//! account transport, audio locks or per-frame event broadcast in this task.
use super::{sdp::Remote, Codec};
use rtp_engine::{
    rtp::{
        build_rtcp_sr,
        video::{
            contains_pli, video_timestamp, H264Packetizer, H264Receiver, SenderClock, VideoBatch,
            VideoStats, Vp8Packetizer, Vp8Receiver, CLOCK_RATE, MAX_FRAME_BYTES,
        },
        RtpPacket, RtpView,
    },
    srtp::{SrtpContext, AUTH_TAG_LEN},
    RtpSockets,
};
use serde::Serialize;
use std::{
    net::SocketAddr,
    num::NonZeroU32,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, Mutex},
    task::JoinHandle,
    time::{interval, timeout, MissedTickBehavior},
};
use zeroize::{Zeroize, Zeroizing};

const MAX_AGE: Duration = Duration::from_millis(150);
const PAYLOAD: usize = 1_100;

// The video packetizers use a fixed RTP header with no extensions.
// Leave room for an authentication tag even on the largest fragment.
const WIRE_CAPACITY: usize = 12 + PAYLOAD + AUTH_TAG_LEN;

fn write_datagram<'a>(
    packet: &RtpPacket,
    wire: &'a mut Vec<u8>,
    encryption: Option<&mut SrtpContext>,
) -> Option<&'a [u8]> {
    let len = packet
        .header
        .header_length()
        .checked_add(packet.payload.len())?;
    if len > WIRE_CAPACITY - AUTH_TAG_LEN {
        return None;
    }
    wire.resize(len, 0);
    packet.write_to(wire)?;
    if let Some(ctx) = encryption {
        ctx.protect_rtp_in_place(wire).ok()?;
    }
    Some(wire)
}

struct Encoded {
    camera: u32,
    timestamp_us: u64,
    queued: Instant,
    bytes: Vec<u8>,
}

struct Picture {
    complete: Instant,
    keyframe: bool,
    timestamp: u32,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Controls {
    // A new preview gets a new nonzero number. Even a queued frame must
    // still match the currently approved preview before each packet leaves.
    camera: AtomicU32,
    paused: AtomicBool,
    refresh_encoder: AtomicBool,
    refresh_decoder: AtomicBool,
    sent: AtomicU64,
    received: AtomicU64,
    discarded: AtomicU64,
    lost: AtomicU64,
    late: AtomicU64,
    invalid: AtomicU64,
    pli: AtomicU64,
    jitter_us: AtomicU64,
    first_frame_ms: AtomicU64,
    last_frame_ms: AtomicU64,
    reports: AtomicU64,
    drift_us: AtomicU64,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Statistics {
    sent: u64,
    received: u64,
    discarded: u64,
    lost: u64,
    late: u64,
    invalid: u64,
    pli: u64,
    jitter_ms: f64,
    first_frame_ms: Option<u64>,
    since_frame_ms: Option<u64>,
    sender_reports: u64,
    clock_drift_ms: f64,
}

#[derive(Clone)]
pub(super) struct Bridge {
    tx: mpsc::Sender<Encoded>,
    rx: Arc<Mutex<mpsc::Receiver<Picture>>>,
    controls: Arc<Controls>,
}

impl Bridge {
    pub fn send(&self, camera: u32, timestamp_us: u64, bytes: &[u8]) -> Result<bool, String> {
        let c = &self.controls;
        if bytes.is_empty()
            || bytes.len() > MAX_FRAME_BYTES
            || camera == 0
            || camera != c.camera.load(Ordering::Acquire)
            || c.paused.load(Ordering::Acquire)
        {
            return Err("Camera is closed".into());
        }
        match self.tx.try_send(Encoded {
            camera,
            timestamp_us,
            queued: Instant::now(),
            bytes: bytes.to_vec(),
        }) {
            Ok(()) => Ok(c.refresh_encoder.swap(false, Ordering::AcqRel)),
            Err(mpsc::error::TrySendError::Full(_)) => {
                c.discarded.fetch_add(1, Ordering::Relaxed);
                Ok(true)
            }
            Err(_) => Err("Video session ended".into()),
        }
    }

    /// Only one read may be outstanding per track. A stale consumer cannot
    /// accumulate decoder work or retain a live sender after hangup.
    pub async fn read(&self) -> Vec<u8> {
        let Ok(mut rx) = self.rx.try_lock() else {
            return Vec::new();
        };
        let Ok(Some(picture)) = timeout(Duration::from_millis(250), rx.recv()).await else {
            return Vec::new();
        };
        if self.controls.paused.load(Ordering::Acquire) || picture.complete.elapsed() > MAX_AGE {
            self.refresh();
            return Vec::new();
        }
        let mut out = Vec::with_capacity(5 + picture.bytes.len());
        out.push(u8::from(picture.keyframe));
        out.extend(picture.timestamp.to_be_bytes());
        out.extend(picture.bytes);
        out
    }

    pub fn refresh(&self) {
        self.controls.refresh_decoder.store(true, Ordering::Release);
    }
}

pub(in crate::sip) struct Session {
    pub id: u32,
    pub port: u16,
    pub(super) peer: Remote,
    pub key: Option<Zeroizing<String>>,
    pub(super) bridge: Bridge,
    started: Instant,
    task: JoinHandle<()>,
}

fn nonzero_id() -> u32 {
    rand::random::<u32>().max(1)
}

impl Session {
    pub(super) fn start(
        pair: RtpSockets,
        peer: Remote,
        key: Option<Zeroizing<String>>,
    ) -> Option<Self> {
        let (enc, dec) = match (&key, &peer.key) {
            (Some(ours), Some(theirs)) if ours != theirs => (
                Some(SrtpContext::from_base64(ours).ok()?),
                Some(SrtpContext::from_base64(theirs).ok()?),
            ),
            (None, None) => (None, None),
            _ => return None,
        };
        let ssrc = nonzero_id();
        let sender = match peer.codec {
            Codec::H264 => {
                Sender::H264(H264Packetizer::new(peer.pt, ssrc, rand::random(), PAYLOAD).ok()?)
            }
            Codec::Vp8 => {
                Sender::Vp8(Vp8Packetizer::new(peer.pt, ssrc, rand::random(), PAYLOAD).ok()?)
            }
        };
        let port = pair.port();
        let started = Instant::now();
        let (tx, to_wire) = mpsc::channel(2);
        let (to_display, rx) = mpsc::channel(2);
        let controls = Arc::new(Controls::default());
        let bridge = Bridge {
            tx,
            rx: Arc::new(Mutex::new(rx)),
            controls: controls.clone(),
        };
        let worker = Worker {
            pair,
            remote: peer.address,
            codec: peer.codec,
            pt: peer.pt,
            pli: peer.pli,
            parameter_sets: peer.parameter_sets.clone(),
            ssrc,
            started,
            enc,
            dec,
            sender,
            receiver: None,
            remote_ssrc: None,
            controls,
            to_wire,
            to_display,
            initial_ts: rand::random(),
            start_timestamp: None,
            packets: 0,
            octets: 0,
            clock: None,
            transit: None,
            jitter: 0.0,
        };
        let task = tokio::spawn(worker.run());
        Some(Self {
            id: nonzero_id(),
            port,
            peer,
            key,
            bridge,
            started,
            task,
        })
    }

    pub fn encrypted(&self) -> bool {
        self.key.is_some()
    }

    pub fn camera(&self, enabled: bool) -> u32 {
        let c = &self.bridge.controls;
        let lease =
            if enabled && !c.paused.load(Ordering::Acquire) && self.peer.direction.mirror().sends()
            {
                nonzero_id()
            } else {
                0
            };
        c.camera.store(lease, Ordering::Release);
        lease
    }

    pub fn camera_active(&self) -> bool {
        self.bridge.controls.camera.load(Ordering::Acquire) != 0
    }
    pub fn paused(&self) -> bool {
        self.bridge.controls.paused.load(Ordering::Acquire)
    }

    pub fn pause(&self, paused: bool) {
        let c = &self.bridge.controls;
        if c.paused.swap(paused, Ordering::AcqRel) != paused {
            self.camera(false);
            self.bridge.refresh();
            if let Ok(mut rx) = self.bridge.rx.try_lock() {
                while rx.try_recv().is_ok() {}
            }
        }
    }

    pub fn statistics(&self) -> Statistics {
        let c = &self.bridge.controls;
        let first = c.first_frame_ms.load(Ordering::Relaxed);
        let last = c.last_frame_ms.load(Ordering::Relaxed);
        Statistics {
            sent: c.sent.load(Ordering::Relaxed),
            received: c.received.load(Ordering::Relaxed),
            discarded: c.discarded.load(Ordering::Relaxed),
            lost: c.lost.load(Ordering::Relaxed),
            late: c.late.load(Ordering::Relaxed),
            invalid: c.invalid.load(Ordering::Relaxed),
            pli: c.pli.load(Ordering::Relaxed),
            jitter_ms: c.jitter_us.load(Ordering::Relaxed) as f64 / 1000.0,
            first_frame_ms: (first != 0).then_some(first),
            since_frame_ms: (last != 0)
                .then(|| (self.started.elapsed().as_millis() as u64).saturating_sub(last)),
            sender_reports: c.reports.load(Ordering::Relaxed),
            clock_drift_ms: c.drift_us.load(Ordering::Relaxed) as f64 / 1000.0,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.pause(true);
        self.task.abort();
    }
}

enum Sender {
    H264(H264Packetizer),
    Vp8(Vp8Packetizer),
}
impl Sender {
    fn packetize<'a>(
        &mut self,
        ts: u32,
        frame: &[u8],
        batch: &'a mut VideoBatch,
    ) -> Option<&'a [RtpPacket]> {
        match self {
            Self::H264(p) => p.packetize_annex_b_into(ts, frame, batch).ok(),
            Self::Vp8(p) => p.packetize_into(ts, frame, batch).ok(),
        }
    }
}

// Retain fragment storage only for the currently approved camera. The
// packetizer itself keeps its sequence numbers across stops and restarts.
struct SendBuffers {
    camera: u32,
    batch: VideoBatch,
    wire: Vec<u8>,
}

impl SendBuffers {
    fn new() -> Self {
        Self {
            camera: 0,
            batch: VideoBatch::default(),
            wire: Vec::with_capacity(WIRE_CAPACITY),
        }
    }

    fn sync_camera(&mut self, camera: u32) {
        if self.camera != camera {
            self.camera = camera;
            self.batch = VideoBatch::default();
            self.wire.zeroize();
        }
    }
}

enum Receiver {
    H264(H264Receiver),
    Vp8(Vp8Receiver),
}

impl Receiver {
    fn new(codec: Codec, pt: u8, ssrc: u32) -> Option<Self> {
        match codec {
            Codec::H264 => Some(Self::H264(H264Receiver::new(pt, ssrc).ok()?)),
            Codec::Vp8 => Some(Self::Vp8(Vp8Receiver::new(pt, ssrc).ok()?)),
        }
    }
    fn pictures(&mut self, packet: Option<&[u8]>, now: Duration) -> Vec<Picture> {
        match self {
            Self::H264(rx) => {
                let frames = match packet {
                    Some(p) => rx.push_rtp(p, now),
                    None => rx.poll(now),
                };
                frames
                    .into_iter()
                    .map(|p| Picture {
                        complete: Instant::now(),
                        keyframe: p.is_idr,
                        timestamp: p.timestamp,
                        bytes: p.annex_b,
                    })
                    .collect()
            }
            Self::Vp8(rx) => {
                let frames = match packet {
                    Some(p) => rx.push_rtp(p, now),
                    None => rx.poll(now),
                };
                frames
                    .into_iter()
                    .map(|p| Picture {
                        complete: Instant::now(),
                        keyframe: p.is_keyframe,
                        timestamp: p.timestamp,
                        bytes: p.data,
                    })
                    .collect()
            }
        }
    }
    fn request(&mut self) {
        match self {
            Self::H264(r) => r.request_keyframe(),
            Self::Vp8(r) => r.request_keyframe(),
        }
    }
    fn pli(&mut self, ssrc: u32, now: Duration) -> Option<[u8; 12]> {
        match self {
            Self::H264(r) => r.take_pli(ssrc, now),
            Self::Vp8(r) => r.take_pli(ssrc, now),
        }
    }
    fn stats(&self) -> VideoStats {
        match self {
            Self::H264(r) => r.stats(),
            Self::Vp8(r) => r.stats(),
        }
    }
}

struct Worker {
    pair: RtpSockets,
    remote: SocketAddr,
    codec: Codec,
    pt: u8,
    pli: bool,
    parameter_sets: Vec<u8>,
    ssrc: u32,
    started: Instant,
    enc: Option<SrtpContext>,
    dec: Option<SrtpContext>,
    sender: Sender,
    receiver: Option<Receiver>,
    remote_ssrc: Option<u32>,
    controls: Arc<Controls>,
    to_wire: mpsc::Receiver<Encoded>,
    to_display: mpsc::Sender<Picture>,
    initial_ts: u32,
    start_timestamp: Option<(u64, Duration)>,
    packets: u32,
    octets: u32,
    clock: Option<SenderClock>,
    transit: Option<u32>,
    jitter: f64,
}

/// Round the origin once and convert the full capture offset independently.
/// Otherwise a fractional start tick can turn a 24 fps interval into 3,751
/// ticks. Never round each individual frame interval and accumulate drift.
fn capture_time(
    initial: u32,
    anchor: &mut Option<(u64, Duration)>,
    now: Duration,
    capture_us: u64,
) -> u32 {
    let (first, origin) = *anchor.get_or_insert((capture_us, now));
    let offset = Duration::from_micros(capture_us.saturating_sub(first));
    if capture_us < first || (origin + offset).abs_diff(now) > Duration::from_millis(500) {
        // Capture restarted or the system slept.
        *anchor = Some((capture_us, now));
        return video_timestamp(initial, now);
    }
    video_timestamp(video_timestamp(initial, origin), offset)
}

impl Worker {
    fn control_peer(&self) -> SocketAddr {
        SocketAddr::new(self.remote.ip(), self.remote.port() + 1)
    }

    async fn run(mut self) {
        let mut buffers = SendBuffers::new();
        let mut rtp = vec![0u8; 65536];
        let mut rtcp = vec![0u8; 65536];
        let mut tick = interval(Duration::from_millis(12));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut report = interval(Duration::from_secs(2));
        report.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                data = self.pair.rtp().recv_from(&mut rtp) => {
                    let Ok((n, source)) = data else { break };
                    if source == self.remote && !self.controls.paused.load(Ordering::Acquire) {
                        self.receive_rtp(&mut rtp[..n]);
                    }
                }
                data = self.pair.rtcp().recv_from(&mut rtcp) => {
                    let Ok((n, source)) = data else { break };
                    if source == self.control_peer() { self.receive_rtcp(&rtcp[..n]); }
                }
                input = self.to_wire.recv() => {
                    let Some(input) = input else { break };
                    self.transmit(input, &mut buffers).await;
                }
                _ = tick.tick() => {
                    // Release the last picture even when closing the camera
                    // means there is no further input on this session.
                    buffers.sync_camera(self.controls.camera.load(Ordering::Acquire));
                    if !self.controls.paused.load(Ordering::Acquire) { self.poll().await; }
                }
                _ = report.tick() => {
                    if self.packets > 0 && !self.controls.paused.load(Ordering::Acquire) {
                        self.control(None).await;
                    }
                }
            }
        }
        self.controls.paused.store(true, Ordering::Release);
        self.controls.camera.store(0, Ordering::Release);
    }

    fn capture_timestamp(&mut self, frame: &Encoded) -> u32 {
        capture_time(
            self.initial_ts,
            &mut self.start_timestamp,
            self.started.elapsed(),
            frame.timestamp_us,
        )
    }

    async fn transmit(&mut self, frame: Encoded, buffers: &mut SendBuffers) {
        if self.controls.camera.load(Ordering::Acquire) != frame.camera {
            return;
        }
        if frame.queued.elapsed() > MAX_AGE {
            self.controls.discarded.fetch_add(1, Ordering::Relaxed);
            self.controls.refresh_encoder.store(true, Ordering::Release);
            return;
        }
        buffers.sync_camera(frame.camera);
        let timestamp = self.capture_timestamp(&frame);
        let Some(packets) = self
            .sender
            .packetize(timestamp, &frame.bytes, &mut buffers.batch)
        else {
            self.controls.invalid.fetch_add(1, Ordering::Relaxed);
            self.controls.refresh_encoder.store(true, Ordering::Release);
            return;
        };
        for (index, packet) in packets.iter().enumerate() {
            if index > 0 && index % 8 == 0 {
                tokio::task::yield_now().await;
            }
            if self.controls.camera.load(Ordering::Acquire) != frame.camera
                || self.controls.paused.load(Ordering::Acquire)
            {
                return;
            }
            let Some(data) = write_datagram(packet, &mut buffers.wire, self.enc.as_mut()) else {
                self.controls.invalid.fetch_add(1, Ordering::Relaxed);
                self.controls.refresh_encoder.store(true, Ordering::Release);
                return;
            };
            if self.pair.rtp().send_to(data, self.remote).await.is_err() {
                self.controls.refresh_encoder.store(true, Ordering::Release);
                return;
            }
            self.packets = self.packets.wrapping_add(1);
            self.octets = self.octets.wrapping_add(packet.payload.len() as u32);
        }
        self.controls.sent.fetch_add(1, Ordering::Relaxed);
    }

    fn receive_rtp(&mut self, data: &mut [u8]) {
        // Authenticate before interpreting the packet or pinning its SSRC.
        // The decrypted view lives only while processing this UDP datagram.
        let data: &[u8] = if let Some(ctx) = &mut self.dec {
            let Ok(plain) = ctx.unprotect_rtp_in_place(data) else {
                self.controls.invalid.fetch_add(1, Ordering::Relaxed);
                return;
            };
            plain
        } else {
            data
        };
        let Some(h) = RtpView::parse(data).filter(|h| !h.payload.is_empty()) else {
            self.controls.invalid.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if h.payload_type != self.pt || self.remote_ssrc.is_some_and(|s| s != h.ssrc) {
            return;
        }
        if self.receiver.is_none() {
            self.remote_ssrc = Some(h.ssrc);
            self.receiver = Receiver::new(self.codec, self.pt, h.ssrc);
        }
        let elapsed = self.started.elapsed();
        let transit = video_timestamp(0, elapsed).wrapping_sub(h.timestamp);
        if let Some(previous) = self.transit.replace(transit) {
            let delta = (transit.wrapping_sub(previous) as i32).unsigned_abs() as f64;
            self.jitter += (delta - self.jitter) / 16.0;
            self.controls.jitter_us.store(
                (self.jitter * 1_000_000.0 / f64::from(CLOCK_RATE)) as u64,
                Ordering::Relaxed,
            );
        }
        if let Some(rx) = &mut self.receiver {
            let pictures = rx.pictures(Some(data), elapsed);
            self.deliver(pictures);
        }
    }

    fn deliver(&mut self, pictures: Vec<Picture>) {
        for mut picture in pictures {
            if picture.keyframe && !self.parameter_sets.is_empty() {
                let mut combined = self.parameter_sets.clone();
                combined.append(&mut picture.bytes);
                picture.bytes = combined;
            }
            let c = &self.controls;
            let ms = (self.started.elapsed().as_millis() as u64).max(1);
            if self.to_display.try_send(picture).is_err() {
                c.discarded.fetch_add(1, Ordering::Relaxed);
                c.refresh_decoder.store(true, Ordering::Release);
                break;
            }
            c.received.fetch_add(1, Ordering::Relaxed);
            c.last_frame_ms.store(ms, Ordering::Relaxed);
            let _ = c
                .first_frame_ms
                .compare_exchange(0, ms, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    async fn poll(&mut self) {
        let now = self.started.elapsed();
        let Some(rx) = &mut self.receiver else {
            return;
        };
        let c = &self.controls;
        if c.refresh_decoder.swap(false, Ordering::AcqRel) {
            rx.request();
        }
        let pictures = rx.pictures(None, now);
        let stats = rx.stats();
        c.lost.store(stats.lost_packets, Ordering::Relaxed);
        c.late.store(stats.late_packets, Ordering::Relaxed);
        c.pli.store(stats.plis, Ordering::Relaxed);
        if self.pli {
            if let Some(pli) = rx.pli(self.ssrc, now) {
                self.control(Some(pli)).await;
            }
        }
        self.deliver(pictures);
    }

    /// PLI is carried in compound RTCP with a receiver/sender report and a
    /// random, per-track CNAME. Video and voice use the system NTP clock.
    async fn control(&mut self, pli: Option<[u8; 12]>) {
        let mut data = if self.packets > 0 {
            build_rtcp_sr(
                self.ssrc,
                self.packets,
                self.octets,
                video_timestamp(self.initial_ts, self.started.elapsed()),
            )
        } else {
            let mut rr = vec![0x80, 201, 0, 1];
            rr.extend(self.ssrc.to_be_bytes());
            rr
        };
        data.extend([0x81, 202, 0, 4]);
        data.extend(self.ssrc.to_be_bytes());
        data.extend([1, 8]);
        data.extend(format!("{:08x}", self.ssrc).bytes());
        data.extend([0, 0]);
        if let Some(pli) = pli {
            data.extend(pli);
        }
        let wire = if let Some(ctx) = &mut self.enc {
            let Ok(encrypted) = ctx.protect_rtcp(&data) else {
                return;
            };
            encrypted
        } else {
            data
        };
        let _ = self.pair.rtcp().send_to(&wire, self.control_peer()).await;
    }

    fn receive_rtcp(&mut self, data: &[u8]) {
        let plain;
        let data = if let Some(ctx) = &mut self.dec {
            let Ok(decoded) = ctx.unprotect_rtcp(data) else {
                return;
            };
            plain = decoded;
            &plain
        } else {
            data
        };
        if self.pli && contains_pli(data, self.ssrc) {
            self.controls.refresh_encoder.store(true, Ordering::Release);
        }
        if let Some(clock) = self
            .remote_ssrc
            .and_then(|source| SenderClock::from_rtcp(data, source))
        {
            if let Some(previous) = self.clock {
                let expected =
                    previous.ntp_at(clock.timestamp, NonZeroU32::new(CLOCK_RATE).unwrap());
                let drift = (expected.wrapping_sub(clock.ntp) as i64).unsigned_abs();
                self.controls.drift_us.store(
                    ((u128::from(drift) * 1_000_000) >> 32) as u64,
                    Ordering::Relaxed,
                );
            }
            self.controls.reports.fetch_add(1, Ordering::Relaxed);
            self.clock = Some(clock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sip::builder::Direction;
    use tokio::net::UdpSocket;

    fn endpoint(port: u16, codec: Codec, key: Option<Zeroizing<String>>) -> Remote {
        Remote {
            index: 1,
            address: SocketAddr::from(([127, 0, 0, 1], port)),
            codec,
            pt: codec.default_pt(),
            direction: Direction::SendRecv,
            pli: true,
            key,
            tag: "1".into(),
            parameter_sets: vec![],
            asymmetric: true,
        }
    }

    async fn pair(codec: Codec, secure: bool) -> (Session, Session) {
        let a = RtpSockets::allocate().await.unwrap();
        let b = RtpSockets::allocate().await.unwrap();
        let ka = secure.then(|| Zeroizing::new(SrtpContext::generate().unwrap().1));
        let kb = secure.then(|| Zeroizing::new(SrtpContext::generate().unwrap().1));
        let peer1 = endpoint(b.port(), codec, kb.clone());
        let peer2 = endpoint(a.port(), codec, ka.clone());
        let a = Session::start(a, peer1, ka).unwrap();
        let b = Session::start(b, peer2, kb).unwrap();
        (a, b)
    }

    fn sample(codec: Codec, fill: u8) -> Vec<u8> {
        let mut encoded = match codec {
            Codec::H264 => vec![0, 0, 0, 1, 0x65],
            Codec::Vp8 => vec![0x10, 2, 0, 0x9d, 0x01, 0x2a, 0x80, 2, 0x68, 1],
        };
        encoded.resize(4_000, fill);
        encoded
    }

    async fn receive(b: &Bridge) -> Vec<u8> {
        timeout(Duration::from_secs(3), async {
            loop {
                let data = b.read().await;
                if !data.is_empty() {
                    return data;
                }
            }
        })
        .await
        .expect("video received")
    }

    #[test]
    fn capture_time_preserves_frame_spacing_across_start_phases_and_wrap() {
        for nanos in [0, 5_300, 5_555, 5_556, 11_111, 123_456_789] {
            let initial = u32::MAX - 1_000;
            let start = Duration::from_nanos(nanos);
            let mut anchor = None;
            let base = capture_time(initial, &mut anchor, start, 1_000_000);
            for frame in 1..=240_u64 {
                let us = (frame * 1_000_000 + 12) / 24;
                let now = start + Duration::from_micros(us + 100);
                let ts = capture_time(initial, &mut anchor, now, 1_000_000 + us);
                assert_eq!(ts.wrapping_sub(base), (frame * 3_750) as u32);
            }
        }
    }

    #[test]
    fn capture_time_reanchors_on_camera_restart_and_after_sleep() {
        let mut anchor = None;
        let clock = |ms| Duration::from_millis(ms);
        assert_eq!(capture_time(20, &mut anchor, clock(0), 90_000), 20);
        assert_eq!(capture_time(20, &mut anchor, clock(20), 0), 1_820);
        assert_eq!(capture_time(20, &mut anchor, clock(40), 20_000), 3_620);
        assert_eq!(capture_time(20, &mut anchor, clock(1_500), 40_000), 135_020);
        assert_eq!(capture_time(20, &mut anchor, clock(1_520), 60_000), 136_820);
    }

    #[tokio::test]
    async fn video_between_two_endpoints_both_codecs_both_profiles_and_hold_privacy() {
        for codec in [Codec::H264, Codec::Vp8] {
            for secure in [false, true] {
                let (a, b) = pair(codec, secure).await;
                assert_ne!(a.port, b.port);
                assert_eq!(a.encrypted(), secure);
                let one = sample(codec, 0x25);
                let two = sample(codec, 0x35);
                assert!(a.bridge.send(0, 0, &one).is_err());
                let ca = a.camera(true);
                let cb = b.camera(true);
                a.bridge.send(ca, 0, &one).unwrap();
                b.bridge.send(cb, 0, &two).unwrap();
                let (recv_a, recv_b) = tokio::join!(receive(&a.bridge), receive(&b.bridge));
                assert_eq!(&recv_a[5..], &two);
                assert_eq!(&recv_b[5..], &one);
                assert_eq!(recv_b[0], 1);
                a.bridge.send(ca, 41_667, &one).unwrap();
                let next = receive(&b.bridge).await;
                let ts = |v: &[u8]| u32::from_be_bytes(v[1..5].try_into().unwrap());
                assert_eq!(ts(&next).wrapping_sub(ts(&recv_b)), 3750);
                b.bridge.refresh();
                timeout(Duration::from_secs(2), async {
                    while !a.bridge.controls.refresh_encoder.load(Ordering::Acquire) {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("compound PLI reaches the far-end encoder");
                a.pause(true);
                assert!(a.bridge.send(ca, 0, &one).is_err());
                a.pause(false);
                assert!(
                    a.bridge.send(ca, 0, &one).is_err(),
                    "resuming cannot restore consent"
                );
                let renewed = a.camera(true);
                assert_ne!(ca, renewed);
                let bridge = a.bridge.clone();
                let port = a.port;
                drop(a);
                assert!(bridge.send(renewed, 0, &one).is_err());
                tokio::task::yield_now().await;
                assert!(UdpSocket::bind(("0.0.0.0", port)).await.is_ok());
                assert!(UdpSocket::bind(("0.0.0.0", port + 1)).await.is_ok());
            }
        }
    }

    #[test]
    fn both_packetizers_reuse_fragments_without_resending_the_previous_picture() {
        for codec in [Codec::H264, Codec::Vp8] {
            let mut sequence = 65_534;
            let mut sender = match codec {
                Codec::H264 => {
                    Sender::H264(H264Packetizer::new(113, 71, sequence, PAYLOAD).unwrap())
                }
                Codec::Vp8 => Sender::Vp8(Vp8Packetizer::new(113, 71, sequence, PAYLOAD).unwrap()),
            };
            let mut buffers = SendBuffers::new();
            let mut receiver = Receiver::new(codec, 113, 71).unwrap();
            let mut allocation = None;
            for (ts, bytes, fill, count) in [
                (90_000, 4_000, 0x22, 4),
                (93_750, 60, 0x44, 1),
                (97_500, 4_000, 0x66, 4),
            ] {
                buffers.sync_camera(37);
                // A rejected input cannot consume sequence numbers or
                // cause a subsequent small frame to send stale fragments.
                assert!(sender.packetize(ts, &[0xff], &mut buffers.batch).is_none());
                let mut picture = sample(codec, fill);
                picture.truncate(bytes);
                let packets = sender.packetize(ts, &picture, &mut buffers.batch).unwrap();
                assert_eq!(packets.len(), count);
                let payload = packets[0].payload.as_ptr();
                assert_eq!(payload, *allocation.get_or_insert(payload));
                let mut received = Vec::new();
                for (i, packet) in packets.iter().enumerate() {
                    assert_eq!(packet.header.sequence, sequence);
                    sequence = sequence.wrapping_add(1);
                    assert_eq!(packet.header.timestamp, ts);
                    assert_eq!(packet.header.marker, i + 1 == count);
                    let wire = write_datagram(packet, &mut buffers.wire, None).unwrap();
                    received.extend(receiver.pictures(Some(wire), Duration::ZERO));
                }
                assert_eq!(received.len(), 1);
                assert_eq!(received[0].bytes, picture);
            }
            assert!(!buffers.wire.is_empty());
            buffers.sync_camera(0);
            assert!(buffers.wire.is_empty());
            assert!(buffers.wire.capacity() >= WIRE_CAPACITY);
        }
    }

    #[test]
    fn video_wire_buffer_survives_short_fragments_and_srtp_rollover_without_reallocation() {
        let mut buffer = Vec::with_capacity(WIRE_CAPACITY);
        let ptr = buffer.as_ptr();
        let (mut tx, key) = SrtpContext::generate().unwrap();
        let mut peer = SrtpContext::from_base64(&key).unwrap();
        for (seq, size) in [(65534, PAYLOAD), (65535, 38), (0, PAYLOAD), (1, 7)] {
            let packet = RtpPacket::simple(102, seq, 45000, 71, vec![0x67; size]);
            let expected = packet.to_bytes();
            let plain = write_datagram(&packet, &mut buffer, None).unwrap();
            assert_eq!(plain, expected);
            let protected = write_datagram(&packet, &mut buffer, Some(&mut tx)).unwrap();
            assert_eq!(protected.len(), expected.len() + AUTH_TAG_LEN);
            assert_eq!(peer.unprotect_rtp(protected).unwrap(), expected);
            assert_eq!(buffer.as_ptr(), ptr);
        }
        let oversized = RtpPacket::simple(102, 2, 45000, 71, vec![0; PAYLOAD + 1]);
        assert!(write_datagram(&oversized, &mut buffer, Some(&mut tx)).is_none());
    }

    #[tokio::test]
    async fn invalid_rtp_padding_cannot_pin_the_track_to_the_wrong_source_id() {
        let pair = RtpSockets::allocate().await.unwrap();
        let peer = RtpSockets::allocate().await.unwrap();
        let dest = SocketAddr::from(([127, 0, 0, 1], pair.port()));
        let receiver =
            Session::start(pair, endpoint(peer.port(), Codec::H264, None), None).unwrap();
        let mut malformed = RtpPacket::simple(102, 1, 1, 111, vec![0x65, 0x22, 0]);
        malformed.header.padding = true;
        malformed.header.marker = true;
        peer.rtp()
            .send_to(&malformed.to_bytes(), dest)
            .await
            .unwrap();
        let mut valid = RtpPacket::simple(102, 2, 2, 222, vec![0x65, 0x33, 0, 0, 0, 4]);
        valid.header.padding = true;
        valid.header.marker = true;
        peer.rtp().send_to(&valid.to_bytes(), dest).await.unwrap();
        assert_eq!(
            &receive(&receiver.bridge).await[5..],
            &[0, 0, 0, 1, 0x65, 0x33]
        );
    }

    #[tokio::test]
    async fn video_drops_wrong_source_plaintext_on_secure_track_and_replay() {
        let pair = RtpSockets::allocate().await.unwrap();
        let peer = RtpSockets::allocate().await.unwrap();
        let (mut tx, key) = SrtpContext::generate().unwrap();
        let dest = SocketAddr::from(([127, 0, 0, 1], pair.port()));
        let remote = endpoint(peer.port(), Codec::H264, Some(Zeroizing::new(key)));
        let receiver = Session::start(
            pair,
            remote,
            Some(Zeroizing::new(SrtpContext::generate().unwrap().1)),
        )
        .unwrap();
        let mut packetizer = H264Packetizer::new(102, 42, 1, 1100).unwrap();
        let packet = packetizer.packetize(91_001, &[&[0x65, 0x22]]).unwrap()[0].to_bytes();
        let encrypted = tx.protect_rtp(&packet).unwrap();
        let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        stranger.send_to(&encrypted, dest).await.unwrap();
        peer.rtp().send_to(&packet, dest).await.unwrap();
        assert!(receiver.bridge.read().await.is_empty());
        peer.rtp().send_to(&encrypted, dest).await.unwrap();
        assert_eq!(
            &receive(&receiver.bridge).await[5..],
            &[0, 0, 0, 1, 0x65, 0x22]
        );
        peer.rtp().send_to(&encrypted, dest).await.unwrap();
        assert!(receiver.bridge.read().await.is_empty());
        assert!(receiver.statistics().invalid >= 2);
    }

    /// The optional FFmpeg proof supplies a synthetic video sequence.
    /// Keep file framing out of RTP. Rebuild the stream for an independent
    /// decoder to check both the keyframes and all dependent pictures.
    #[tokio::test]
    #[ignore = "requires test frames generated by scripts/video-loopback.sh"]
    async fn video_encoded_frame_loopback() {
        let directory = std::path::PathBuf::from(std::env::var_os("ARIA_VIDEO_TEST_DIR").unwrap());
        let sizes = std::fs::read_to_string(directory.join("h264.sizes")).unwrap();
        let sizes: Vec<usize> = sizes.lines().map(|s| s.trim().parse().unwrap()).collect();
        assert_eq!(sizes.len(), 54);
        for (codec, name) in [(Codec::H264, "h264"), (Codec::Vp8, "vp8")] {
            let input = std::fs::read(directory.join(format!("{name}.in"))).unwrap();
            for secure in [false, true] {
                let (a, b) = pair(codec, secure).await;
                let leases = [a.camera(true), b.camera(true)];
                let mut remaining = input.as_slice();
                let header = if codec == Codec::Vp8 {
                    assert_eq!(&remaining[..4], b"DKIF");
                    remaining.split_off(..32).unwrap().to_vec()
                } else {
                    Vec::new()
                };
                let mut outputs = [header.clone(), header];
                let mut previous: [Option<u32>; 2] = [None; 2];
                let mut keys = [0, 0];
                let mut pace = interval(Duration::from_secs_f64(1.0 / 24.0));
                pace.set_missed_tick_behavior(MissedTickBehavior::Skip);
                for (i, &h264_size) in sizes.iter().enumerate() {
                    pace.tick().await;
                    let (len, header) = if codec == Codec::Vp8 {
                        let hdr = remaining.split_off(..12).unwrap();
                        (
                            u32::from_le_bytes(hdr[..4].try_into().unwrap()) as usize,
                            hdr,
                        )
                    } else {
                        (h264_size, &[][..])
                    };
                    let frame = remaining.split_off(..len).unwrap();
                    let pts = i as u64 * 1_000_000 / 24;
                    a.bridge.send(leases[0], pts, frame).unwrap();
                    b.bridge.send(leases[1], pts, frame).unwrap();
                    let (left, right) = tokio::join!(receive(&a.bridge), receive(&b.bridge));
                    for (side, picture) in [left, right].iter().enumerate() {
                        keys[side] += usize::from(picture[0] == 1);
                        let ts = u32::from_be_bytes(picture[1..5].try_into().unwrap());
                        if let Some(last) = previous[side].replace(ts) {
                            assert!(
                                (3749..=3751).contains(&ts.wrapping_sub(last)),
                                "90 kHz at 24 fps"
                            );
                        }
                        if codec == Codec::Vp8 {
                            assert_eq!(picture.len() - 5, len);
                            outputs[side].extend_from_slice(header);
                        }
                        outputs[side].extend_from_slice(&picture[5..]);
                    }
                }
                assert!(remaining.is_empty());
                for (side, session, output, keys) in [
                    ("a", a, &outputs[0], keys[0]),
                    ("b", b, &outputs[1], keys[1]),
                ] {
                    assert!(
                        (2..sizes.len()).contains(&keys),
                        "keyframes and delta frames"
                    );
                    let stats = session.statistics();
                    assert_eq!(stats.sent, sizes.len() as u64);
                    assert_eq!(stats.received, stats.sent);
                    assert!(
                        stats.sender_reports > 0,
                        "RTCP sender report on the peer port"
                    );
                    assert_eq!(stats.invalid + stats.lost + stats.discarded, 0);
                    std::fs::write(
                        directory.join(format!("{name}.{side}.{secure}.out")),
                        output,
                    )
                    .unwrap();
                }
            }
        }
    }
}
