import { describe, expect, it } from "vitest";
import { runnerLine, splitExec } from "./runExec";

describe("runnerLine", () => {
  it("names the runner, and the Job on the k8s pool", () => {
    expect(runnerLine(null)).toBeNull();
    expect(runnerLine({ backend: "runner" })).toBeNull();
    expect(runnerLine({ runner: { id: "1", name: "build-1" } })).toBe("build-1");
    expect(runnerLine({ runner: { id: "1", name: "k8s", job: "sy-abc" } })).toBe("k8s pool · Job sy-abc");
  });
});

describe("splitExec", () => {
  it("takes the streams and an agent's JSON text out of the data", () => {
    const parts = splitExec({
      exit_code: 0,
      stdout: "a\nb\n",
      stderr: "",
      agent: { text: '{"ok": true}', turns: 2 },
    });
    expect(parts.stdout).toBe("a\nb\n");
    expect(parts.stderr).toBeNull();
    expect(parts.agentText).toEqual({ json: { ok: true } });
    expect(parts.rest).toEqual({ exit_code: 0, agent: { turns: 2 } });
  });

  it("keeps an agent's prose as text", () => {
    expect(splitExec({ agent: { text: "Done.\n- fixed" } }).agentText).toEqual({ text: "Done.\n- fixed" });
    expect(splitExec({ agent: { text: "{not json" } }).agentText).toEqual({ text: "{not json" });
    expect(splitExec({ backend: "runner" }).agentText).toBeNull();
  });
});
