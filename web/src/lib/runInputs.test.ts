import { describe, expect, it } from "vitest";
import { INPUT_CONTAINS_SECRET, INPUT_STATE, INPUT_TRUNCATED } from "@/api";
import type { RunSetupInput, RunSetupResult } from "@/api";
import { markedText, promptParts, setupStepStates, snapshotTemplate } from "./runInputs";

const step = (result?: RunSetupResult): RunSetupInput => ({ kind: "run", cwd: ".", script: "x", env: {}, max_duration_ms: 1000, result });
const done = (exit_code: number | null, timed_out = false): RunSetupResult => ({ exit_code, timed_out, duration_ms: 5 });

describe("markedText", () => {
  it("reads the server's markers", () => {
    expect(markedText(INPUT_CONTAINS_SECRET)).toEqual({ text: "", marker: "secret" });
    expect(markedText(`echo hi${INPUT_TRUNCATED}`)).toEqual({ text: "echo hi", marker: "truncated" });
    expect(markedText(INPUT_STATE, true)).toEqual({ text: "", marker: "state" });
    expect(markedText("plain")).toEqual({ text: "plain", marker: null });
  });

  it("takes <state> as a marker only in an environment", () => {
    expect(markedText(INPUT_STATE)).toEqual({ text: INPUT_STATE, marker: null });
  });
});

describe("setupStepStates", () => {
  it("shows pending and running steps while the run is live", () => {
    const steps = [step(done(0)), step(), step()];
    expect(setupStepStates(steps, "running").map((s) => s.label)).toEqual(["exit 0", "running…", "pending"]);
    expect(setupStepStates(steps, "queued").map((s) => s.label)).toEqual(["exit 0", "pending", "pending"]);
    expect(setupStepStates(steps, "dispatched").map((s) => s.label)).toEqual(["exit 0", "pending", "pending"]);
  });

  it("says not run only once the run ended", () => {
    const steps = [step(done(1)), step()];
    expect(setupStepStates(steps, "failed")).toEqual([
      { label: "exit 1", tone: "error" },
      { label: "not run", tone: "muted" },
    ]);
  });

  it("tells a step that never started from a timeout", () => {
    const states = setupStepStates([step(done(null)), step(done(null, true))], "failed");
    expect(states.map((s) => s.label)).toEqual(["failed to start (or killed by a signal)", "timed out"]);
    expect(states.every((s) => s.tone === "error")).toBe(true);
  });
});

describe("promptParts", () => {
  const template = "Review {{ repo }} issue {{n}} for {{who}}.";
  const vars = { repo: "kolecko/app", n: 42, who: "" };

  it("highlights each substitution when the template reproduces the prompt", () => {
    const prompt = "/triage Review kolecko/app issue 42 for .\n\n<input>\nmore\n</input>";
    expect(promptParts(prompt, template, vars, "triage")).toEqual([
      { text: "/triage ", param: null },
      { text: "Review ", param: null },
      { text: "kolecko/app", param: "repo" },
      { text: " issue ", param: null },
      { text: "42", param: "n" },
      { text: " for ", param: null },
      { text: ".", param: null },
      { text: "\n\n<input>\nmore\n</input>", param: null },
    ]);
  });

  it("shows the prompt plain when it is not the template's rendering", () => {
    const plain = (prompt: string) => [{ text: prompt, param: null }];
    expect(promptParts("Something else", template, vars, null)).toEqual(plain("Something else"));
    expect(promptParts("Review *** issue 42 for .", template, vars, null)).toEqual(plain("Review *** issue 42 for ."));
    expect(promptParts("No params here", "No params here", {}, null)).toEqual(plain("No params here"));
    expect(promptParts("x", null, vars, null)).toEqual(plain("x"));
  });

  it("finds the template in the run's snapshot", () => {
    expect(snapshotTemplate({ kind: "agent", agent: { spec: { prompt_template: "t" } } })).toBe("t");
    expect(snapshotTemplate({ kind: "command" })).toBeNull();
    expect(snapshotTemplate(null)).toBeNull();
  });
});
