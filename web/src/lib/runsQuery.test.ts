import { describe, expect, it } from "vitest";
import { runsFilterFromQuery, runsQuery } from "./runsQuery";

describe("runsFilterFromQuery", () => {
  it("reads endpoint, status and offset", () => {
    expect(runsFilterFromQuery({ endpoint: "crm", status: "failed", offset: "50" })).toEqual({
      endpoint: "crm",
      status: "failed",
      offset: 50,
    });
  });

  it("falls back to the defaults on a missing or malformed value", () => {
    expect(runsFilterFromQuery({})).toEqual({ endpoint: "", status: "", offset: 0 });
    expect(runsFilterFromQuery({ status: "bogus", offset: "-5" })).toEqual({ endpoint: "", status: "", offset: 0 });
    expect(runsFilterFromQuery({ offset: "1.5" }).offset).toBe(0);
    expect(runsFilterFromQuery({ endpoint: ["a", "b"] }).endpoint).toBe("a");
  });
});

describe("runsQuery", () => {
  it("writes only non-default keys and keeps foreign ones", () => {
    expect(runsQuery({ other: "x", status: "failed" }, { endpoint: "crm", status: "", offset: 0 })).toEqual({
      other: "x",
      endpoint: "crm",
    });
    expect(runsQuery({}, { endpoint: "", status: "running", offset: 100 })).toEqual({ status: "running", offset: "100" });
  });

  it("round-trips", () => {
    const f = { endpoint: "crm", status: "succeeded" as const, offset: 50 };
    expect(runsFilterFromQuery(runsQuery({}, f))).toEqual(f);
  });
});
