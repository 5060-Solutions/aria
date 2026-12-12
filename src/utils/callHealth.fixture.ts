import type { CallHealth } from "./callHealth";

/** A clean, connected call's health for tests, with `over` applied. */
export function health(over: Partial<CallHealth> = {}): CallHealth {
  return {
    callId: "c1",
    codec: "PCMU",
    clockRate: 8000,
    encrypted: true,
    onHold: false,
    packetsSent: 3000,
    packetsReceived: 3000,
    bytesSent: 516_000,
    bytesReceived: 516_000,
    sentPerSecond: 50,
    receivedPerSecond: 50,
    packetsExpected: 3000,
    packetsLost: 0,
    lossPercent: 0,
    recentLossPercent: 0,
    jitterMs: 2,
    msSinceLastPacket: 20,
    rttMs: null,
    remoteLossPercent: null,
    remoteJitterMs: null,
    remoteAddress: "203.0.113.5:40000",
    localPort: 50_000,
    mos: 4.4,
    quality: "good",
    micGaps: 0,
    lateSends: 0,
    cpuPercent: 4,
    heavyLoad: false,
    durationSecs: 60,
    ...over,
  };
}
