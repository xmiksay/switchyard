// Endpoints get one extra concern the other definition stores don't: the resolved plan
// (`GET /api/endpoints/{slug}/plan`) is a separate, per-slug cached fetch, not part of
// `EndpointView` — one `cachedValue` per slug, revalidated like the lists (`lib/freshness`).
import { computed, shallowReactive, watch } from "vue";
import { defineStore } from "pinia";
import { ApiError, endpointsApi } from "@/api";
import type { PlanView } from "@/api";
import { registerList, type RefreshReason } from "@/lib/freshness";
import { cachedValue, type FailureKind } from "./cachedValue";
import { createResourceStore } from "./createResourceStore";

export const useEndpointsStore = createResourceStore("endpoints", endpointsApi);

/** A plan the server refuses now (a 422 after an edit broke the endpoint) must not keep showing
 * the old tools; a 404 is a deleted endpoint, not asked again; anything else may pass. */
export function planFailure(e: unknown): FailureKind {
  if (!(e instanceof ApiError)) return "transient";
  if (e.status === 404) return "gone";
  const retryable = e.status === 401 || e.status === 408 || e.status === 429;
  return e.status >= 400 && e.status < 500 && !retryable ? "definitive" : "transient";
}

type PlanEntry = ReturnType<typeof cachedValue<PlanView | null>>;

export const useEndpointPlanStore = defineStore("endpointPlan", () => {
  const entries = shallowReactive(new Map<string, PlanEntry>());

  function entry(slug: string): PlanEntry {
    let e = entries.get(slug);
    if (!e) {
      e = cachedValue<PlanView | null>((o) => endpointsApi.plan(slug, o), null, planFailure);
      entries.set(slug, e);
    }
    return e;
  }

  /** Always re-reads, one request per slug at a time; from a component, it keeps the plan fresh
   * while that component is mounted. `force`: a screen that shows this plan's error — a
   * transient failure shows too, even over a plan already held. */
  function fetchPlan(slug: string, force = false): Promise<void> {
    return entry(slug).fetch(force ? "force" : "mount");
  }

  const plans = computed(() => {
    const out: Record<string, PlanView> = {};
    for (const [slug, e] of entries) if (e.data.value) out[slug] = e.data.value;
    return out;
  });
  const loading = computed(() => [...entries.values()].some((e) => e.loading.value));

  function planLoading(slug: string): boolean {
    return entries.get(slug)?.loading.value ?? false;
  }
  function planError(slug: string): string | null {
    return entries.get(slug)?.error.value ?? null;
  }

  // An endpoint that left the list (deleted here or elsewhere) takes its plan with it — `sync`, so
  // the removal's own invalidation already skips it.
  const endpoints = useEndpointsStore();
  watch(
    () => endpoints.items,
    (next, prev) => {
      const live = new Set(next.map((ep) => ep.slug));
      for (const ep of prev) if (!live.has(ep.slug)) entries.get(ep.slug)?.retire("endpoint not found");
    },
    { flush: "sync" },
  );

  registerList("endpointPlan", (reason: RefreshReason) => {
    for (const e of entries.values()) e.invalidate(reason);
  });

  return { plans, loading, planLoading, planError, fetchPlan };
});
