import { describe, expect, it } from "vitest";
import { httpStatusTone, runIsLive, runTone } from "./tone";

describe("run tone", () => {
  it("follows the outcome once there is one", () => {
    expect(runTone("succeeded", "ok")).toBe("ok");
    expect(runTone("succeeded", "partial")).toBe("partial");
    expect(runTone("failed", "denied")).toBe("denied");
    expect(runTone("timed_out", "timeout")).toBe("timeout");
  });

  it("falls back to the lifecycle", () => {
    expect(runTone("running", null)).toBe("neutral");
    expect(runTone("cancelled", null)).toBe("denied");
    expect(runTone("interrupted", null)).toBe("denied");
  });

  it("knows which runs may still change", () => {
    expect(runIsLive("running")).toBe(true);
    expect(runIsLive("queued")).toBe(true);
    expect(runIsLive("dispatched")).toBe(true);
    expect(runIsLive("succeeded")).toBe(false);
    expect(runIsLive("cancelled")).toBe(false);
  });
});

describe("http status tone", () => {
  it("splits at 400 and keeps a missing status neutral", () => {
    expect(httpStatusTone(200)).toBe("ok");
    expect(httpStatusTone(399)).toBe("ok");
    expect(httpStatusTone(404)).toBe("error");
    expect(httpStatusTone(null)).toBe("neutral");
  });
});
