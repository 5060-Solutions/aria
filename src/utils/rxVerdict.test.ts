import { describe, expect, it } from "vitest";
import { rxVerdict } from "./rxVerdict";
import type { RtpStats } from "../components/diagnostics/types";

function stats(over: Partial<RtpStats>): RtpStats {
  return {
    packetsSent: 500,
    packetsReceived: 0,
    bytesSent: 40_000,
    bytesReceived: 0,
    packetsLost: 0,
    jitterMs: 0,
    codecName: "opus",
    rxDatagrams: 0,
    srtpAuthFailures: 0,
    srtpReplays: 0,
    otherPayloadType: 0,
    lastOtherPayloadType: null,
    decodedFrames: 0,
    silentFrames: 0,
    decodeFailures: 0,
    lastRxSource: null,
    ...over,
  };
}

describe("rxVerdict", () => {
  it("says nothing while too little has arrived to judge", () => {
    expect(rxVerdict(stats({ packetsSent: 20 }))).toBeNull();
  });

  it("names the step that lost the far end's audio", () => {
    expect(rxVerdict(stats({}))).toBe("nothingArriving");
    expect(rxVerdict(stats({ rxDatagrams: 400, srtpAuthFailures: 400 }))).toBe("notDecrypting");
    expect(
      rxVerdict(
        stats({ rxDatagrams: 400, packetsReceived: 400, otherPayloadType: 400, lastOtherPayloadType: 96 }),
      ),
    ).toBe("wrongPayloadType");
    expect(
      rxVerdict(stats({ rxDatagrams: 400, packetsReceived: 400, decodeFailures: 400 })),
    ).toBe("notDecoding");
    expect(
      rxVerdict(
        stats({ rxDatagrams: 400, packetsReceived: 400, decodedFrames: 400, silentFrames: 400 }),
      ),
    ).toBe("farEndSilent");
  });

  it("is quiet for a call whose audio plays", () => {
    expect(
      rxVerdict(
        stats({ rxDatagrams: 400, packetsReceived: 400, decodedFrames: 400, silentFrames: 30 }),
      ),
    ).toBeNull();
  });
});
