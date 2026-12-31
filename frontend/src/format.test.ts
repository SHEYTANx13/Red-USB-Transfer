import { describe, expect, it } from "vitest";
import { formatBytes, formatEta, formatRateMBs, percent, shortFingerprint, stateLabel } from "./format";

describe("formatBytes", () => {
  it("formats binary units", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1023)).toBe("1023 B");
    expect(formatBytes(1024)).toBe("1.0 KiB");
    expect(formatBytes(4 * 1024 * 1024)).toBe("4.0 MiB");
    expect(formatBytes(3 * 1024 * 1024 * 1024)).toBe("3.0 GiB");
  });
  it("never invents values", () => {
    expect(formatBytes(Number.NaN)).toBe("—");
    expect(formatBytes(-5)).toBe("—");
  });
});

describe("formatRateMBs (decimal MB/s)", () => {
  it("uses decimal mega-bytes", () => {
    expect(formatRateMBs(1_000_000)).toBe("1.0 MB/s");
    expect(formatRateMBs(2_500_000_000)).toBe("2500.0 MB/s");
  });
  it("shows dash for unknown rates", () => {
    expect(formatRateMBs(0)).toBe("—");
  });
});

describe("formatEta", () => {
  it("formats progressively", () => {
    expect(formatEta(30)).toBe("30s");
    expect(formatEta(90)).toBe("1m 30s");
    expect(formatEta(3661)).toBe("1h 1m");
    expect(formatEta(null)).toBe("—");
  });
});

describe("percent", () => {
  it("clamps", () => {
    expect(percent(50, 100)).toBe("50.0%");
    expect(percent(150, 100)).toBe("100.0%");
    expect(percent(1, 0)).toBe("—");
  });
});

describe("shortFingerprint", () => {
  it("abbreviates", () => {
    const fp = "a".repeat(64);
    expect(shortFingerprint(fp)).toBe("aaaaaaaa…aaaaaaaa");
    expect(shortFingerprint("")).toBe("—");
  });
});

describe("stateLabel", () => {
  it("maps backend states honestly", () => {
    expect(stateLabel("DISCONNECTED").title).toContain("No supported direct USB link");
    expect(stateLabel("PAIRING_REQUIRED").tone).toBe("warn");
    expect(stateLabel("PAIRED").tone).toBe("ok");
    expect(stateLabel("SOMETHING_NEW").title).toBe("SOMETHING_NEW");
  });
});
