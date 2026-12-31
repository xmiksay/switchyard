import { describe, expect, it } from "vitest";
import { runErrorList } from "./runErrors";

describe("runErrorList", () => {
  it("keeps the envelope as it is", () => {
    const list = [{ index: 0, name: "get", error: { kind: "http_status", message: "upstream 500" } }, { kind: "runtime", message: "gave up" }];
    expect(runErrorList(list)).toBe(list);
  });

  it("reads a bare run-level object as a one-row list", () => {
    expect(runErrorList({ kind: "runner_lost", message: "the runner went away" })).toEqual([{ kind: "runner_lost", message: "the runner went away" }]);
  });

  it("reads no errors as none", () => {
    expect(runErrorList(null)).toEqual([]);
    expect(runErrorList(undefined)).toEqual([]);
    expect(runErrorList([])).toEqual([]);
  });
});
