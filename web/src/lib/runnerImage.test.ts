import { describe, expect, it } from "vitest";
import { imageProblems, runnerOf } from "./runnerImage";

describe("runner image", () => {
  it("builds the selector, an empty image being none", () => {
    expect(runnerOf("a, b,", "")).toEqual({ labels: ["a", "b"] });
    expect(runnerOf("", " busybox:1.36 ")).toEqual({ labels: [], image: "busybox:1.36" });
  });

  it("mirrors the server's image rules", () => {
    expect(imageProblems({ labels: ["x"] }, "personal")).toEqual([]);
    for (const ok of [
      "busybox",
      "ghcr.io/xmiksay/switchyard-runner:0.2.0",
      "localhost:5000/a/b_c:dev",
      "repo@sha256:0123456789abcdef0123456789abcdef",
    ]) {
      expect(imageProblems({ labels: [], image: ok }, "space"), ok).toEqual([]);
    }
    for (const bad of ["Busybox", "a b", "repo/../x", "x:", "x@sha256:12"]) {
      expect(imageProblems({ labels: [], image: bad }, "space"), bad).toHaveLength(1);
    }
    expect(imageProblems({ labels: ["gpu"], image: "busybox" }, "space")).toHaveLength(1);
    expect(imageProblems({ labels: [], image: "busybox" }, "personal")).toHaveLength(1);
  });
});
