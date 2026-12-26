import { describe, expect, it } from "vitest";
import { singleFlight } from "./singleFlight";

describe("singleFlight", () => {
  it("shares a call in flight and runs again once it settled", async () => {
    let runs = 0;
    let release: () => void = () => {};
    const call = singleFlight(() => {
      runs += 1;
      return new Promise<void>((r) => (release = r));
    });
    const a = call();
    const b = call();
    expect(a).toBe(b);
    release();
    await a;
    void call();
    expect(runs).toBe(2);
  });
});
