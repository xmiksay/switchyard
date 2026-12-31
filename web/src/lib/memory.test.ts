import { describe, expect, it } from "vitest";
import { ApiError } from "@/api";
import {
  byLabel,
  conflictLines,
  contentError,
  fileError,
  h1Of,
  hasConflictMarkers,
  memoryLimitsOf,
  staleVersion,
  writeErrors,
} from "./memory";

describe("memory format hints", () => {
  it("names: the server's slug rule", () => {
    for (const ok of ["a", "0", "deploy-order", "a_b-c9", "a".repeat(64)]) expect(fileError(ok), ok).toBeNull();
    for (const bad of ["-a", "_a", "A", "MEMORY", "a.md", "a/b", "a b", "ä", "a".repeat(65)]) expect(fileError(bad), bad).not.toBeNull();
    expect(fileError("")).toBe("a name is required");
  });

  it("the brief is line 1's heading, trimmed", () => {
    expect(h1Of("# Run migrations first\nbody")).toBe("Run migrations first");
    expect(h1Of("#  padded  \r\nx")).toBe("padded");
    expect(h1Of("## second level")).toBeNull();
    expect(h1Of("no heading")).toBeNull();
  });

  it("content: a brief of at most 150 characters, no NUL", () => {
    expect(contentError("# ok\nbody")).toBeNull();
    expect(contentError(`# ${"é".repeat(150)}`)).toBeNull();
    for (const bad of ["", "no heading", "#no space", "# ", "# tab\there", `# ${"a".repeat(151)}`]) {
      expect(contentError(bad), JSON.stringify(bad)).toMatch(/line 1/);
    }
    expect(contentError("# a\nnul\0")).toMatch(/NUL/);
  });
});

describe("merge markers", () => {
  const merged = "# new\n<<<<<<< stored\nkeep A\n=======\nkeep B\n>>>>>>> run 0000\nafter";

  it("are found by their opening line", () => {
    expect(hasConflictMarkers(merged)).toBe(true);
    expect(hasConflictMarkers("# a\n=======\n")).toBe(false);
  });

  it("split a merged file into its halves", () => {
    expect(conflictLines(merged).map((l) => l.part)).toEqual(["plain", "marker", "stored", "marker", "incoming", "marker", "plain"]);
  });

  it("a separator outside a merge is plain text", () => {
    expect(conflictLines("# a\n=======\n>>>>>>> x").map((l) => l.part)).toEqual(["plain", "plain", "plain"]);
  });
});

describe("who wrote it", () => {
  it("a run by its short id, a person as you or a short id", () => {
    expect(byLabel({ kind: "run", run_id: "0123456789abcdef" }, "me")).toBe("run 01234567");
    expect(byLabel({ kind: "user", user_id: "me" }, "me")).toBe("you");
    expect(byLabel({ kind: "user", user_id: "abcdef0123456789" }, "me")).toBe("abcdef01");
    expect(byLabel({ kind: "user", user_id: null }, "me")).toBe("a person");
  });
});

describe("refusals", () => {
  it("a stale write names the version stored now, or null once deleted", () => {
    expect(staleVersion(new ApiError(409, ["memory_conflict"], { error: "memory_conflict", current_version: 4 }))).toBe(4);
    expect(staleVersion(new ApiError(409, ["memory_conflict"], { error: "memory_conflict", current_version: null }))).toBeNull();
    expect(staleVersion(new ApiError(409, ["other"], { error: "other" }))).toBeUndefined();
    expect(staleVersion(new ApiError(422, ["bad_h1"], { error: "bad_h1" }))).toBeUndefined();
  });

  it("a refused write reads as its message", () => {
    expect(writeErrors(new ApiError(422, ["too_large"], { error: "too_large", message: "the agent's memory would exceed its byte limit" }))).toEqual([
      "the agent's memory would exceed its byte limit",
    ]);
    expect(writeErrors(new ApiError(403, ["no"]))).toEqual(["no"]);
  });
});

describe("the agent form's limits", () => {
  it("leave out empty fields and defaults, so an old hash holds", () => {
    expect(memoryLimitsOf("", "")).toBeUndefined();
    expect(memoryLimitsOf(undefined, undefined)).toBeUndefined();
    expect(memoryLimitsOf(10, 131072)).toBeUndefined();
    expect(memoryLimitsOf(0, "")).toEqual({ max_files: 0 });
    expect(memoryLimitsOf(20, 65536)).toEqual({ max_files: 20, max_bytes: 65536 });
    expect(memoryLimitsOf("", "2048")).toEqual({ max_bytes: 2048 });
  });
});
