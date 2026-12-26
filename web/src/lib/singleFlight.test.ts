import { describe, expect, it } from "vitest";
import { singleFlight } from "./singleFlight";

function gated() {
  let runs = 0;
  const releases: Array<() => void> = [];
  const call = singleFlight(() => {
    runs += 1;
    return new Promise<void>((r) => releases.push(r));
  });
  const release = async () => {
    releases.shift()?.();
    await new Promise((r) => setTimeout(r, 0));
  };
  return { call, release, runs: () => runs };
}

describe("singleFlight", () => {
  it("runs alone, and again once it settled", async () => {
    const g = gated();
    const a = g.call();
    await g.release();
    await a;
    expect(g.runs()).toBe(1);
    void g.call();
    expect(g.runs()).toBe(2);
  });

  it("a call during the flight joins it and reruns once after it", async () => {
    const g = gated();
    const a = g.call();
    const b = g.call();
    const c = g.call();
    expect(b).toBe(a);
    expect(c).toBe(a);
    expect(g.runs()).toBe(1);
    await g.release();
    expect(g.runs()).toBe(2);
    await g.release();
    await a;
    expect(g.runs()).toBe(2);
  });

  it("a rerun is still one call at a time", async () => {
    const g = gated();
    const a = g.call();
    void g.call();
    await g.release();
    expect(g.call()).toBe(a);
    await g.release();
    expect(g.runs()).toBe(3);
    await g.release();
    await a;
  });
});
