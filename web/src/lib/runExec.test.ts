import { describe, expect, it } from "vitest";
import { runnerLine } from "./runExec";

describe("runnerLine", () => {
  it("names the runner, and the Job on the k8s pool", () => {
    expect(runnerLine(null)).toBeNull();
    expect(runnerLine({ backend: "runner" })).toBeNull();
    expect(runnerLine({ runner: { id: "1", name: "build-1" } })).toBe("build-1");
    expect(runnerLine({ runner: { id: "1", name: "k8s", job: "sy-abc" } })).toBe("k8s pool · Job sy-abc");
  });
});
