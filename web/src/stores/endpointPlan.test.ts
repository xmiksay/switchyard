import { held } from "@/test/held";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, endpointsApi, type EndpointView, type PlanView } from "@/api";
import { invalidateLists, MIN_RETURN_AGE_MS, refreshOnReturn, resetFreshness } from "@/lib/freshness";
import { useEndpointPlanStore, useEndpointsStore } from "./endpoints";

const plan = (slug: string, tools = 0) => ({ slug, tools: Array(tools).fill({}) }) as PlanView;
const settle = () => new Promise((r) => setTimeout(r, 0));
const later = () => vi.setSystemTime(Date.now() + MIN_RETURN_AGE_MS + 1);

/** A `plan` whose answers the test settles one by one. */
function gatedPlan() {
  const pending: Array<{ resolve: (v: PlanView) => void; reject: (e: unknown) => void }> = [];
  const read = vi.fn(() => new Promise<PlanView>((resolve, reject) => pending.push({ resolve, reject })));
  vi.spyOn(endpointsApi, "plan").mockImplementation(read);
  return { read, pending };
}

describe("endpoint plans (#47)", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("a forced read joining a quiet one in flight still shows its failure", async () => {
    const g = gatedPlan();
    const store = useEndpointPlanStore();
    const first = held(() => store.fetchPlan("a"));
    g.pending[0]!.resolve(plan("a"));
    await first;

    later();
    refreshOnReturn(); // quiet read in flight
    const forced = held(() => store.fetchPlan("a", true));
    expect(g.read).toHaveBeenCalledTimes(2);
    g.pending[1]!.reject(new Error("offline"));
    await forced;
    expect(store.planError("a")).not.toBeNull();
  });

  it("a quiet refresh keeps the plan on a transient failure", async () => {
    const g = gatedPlan();
    const store = useEndpointPlanStore();
    const first = held(() => store.fetchPlan("a"));
    g.pending[0]!.resolve(plan("a", 2));
    await first;
    invalidateLists();
    g.pending[1]!.reject(new ApiError(503, ["down"]));
    await settle();
    expect(store.plans.a?.tools).toHaveLength(2);
    expect(store.planError("a")).toBeNull();
  });

  it("a quiet refresh the server refuses drops the old tools and shows why", async () => {
    const g = gatedPlan();
    const store = useEndpointPlanStore();
    const first = held(() => store.fetchPlan("a"));
    g.pending[0]!.resolve(plan("a", 2));
    await first;
    invalidateLists(); // e.g. an approval broke the endpoint
    g.pending[1]!.reject(new ApiError(422, ["instance crm is broken"]));
    await settle();
    expect(store.plans.a).toBeUndefined();
    expect(store.planError("a")).toBe("instance crm is broken");
  });

  it("an invalidation during a read reads the plan once more", async () => {
    const g = gatedPlan();
    const store = useEndpointPlanStore();
    const first = held(() => store.fetchPlan("a"));
    invalidateLists();
    g.pending[0]!.resolve(plan("a"));
    await settle();
    expect(g.read).toHaveBeenCalledTimes(2);
    g.pending[1]!.resolve(plan("a", 1));
    await first;
    expect(store.plans.a?.tools).toHaveLength(1);
  });

  it("a 404 drops the plan and later refreshes leave it alone", async () => {
    const g = gatedPlan();
    const store = useEndpointPlanStore();
    const first = held(() => store.fetchPlan("a"));
    g.pending[0]!.resolve(plan("a"));
    await first;
    invalidateLists();
    g.pending[1]!.reject(new ApiError(404, ["not_found"]));
    await settle();
    expect(store.plans.a).toBeUndefined();
    invalidateLists();
    later();
    refreshOnReturn();
    await settle();
    expect(g.read).toHaveBeenCalledTimes(2);
  });

  it("an endpoint deleted through the store takes its plan with it", async () => {
    vi.spyOn(endpointsApi, "list").mockResolvedValue([{ slug: "a" } as EndpointView]);
    vi.spyOn(endpointsApi, "remove").mockResolvedValue(undefined);
    const read = vi.spyOn(endpointsApi, "plan").mockResolvedValue(plan("a"));
    const endpoints = useEndpointsStore();
    const plans = useEndpointPlanStore();
    await held(() => endpoints.fetchList());
    await held(() => plans.fetchPlan("a"));

    await endpoints.remove("a");
    await settle();
    expect(plans.plans.a).toBeUndefined();
    expect(read).toHaveBeenCalledTimes(1);
  });
});
