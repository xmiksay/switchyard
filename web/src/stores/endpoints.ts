// Endpoints get one extra concern the other four definition stores don't: the resolved plan
// (`GET /api/endpoints/{slug}/plan`) is a separate, per-slug cached fetch, not part of `EndpointView`,
// revalidated like the lists (`lib/freshness`).
import { ref } from "vue";
import { defineStore } from "pinia";
import { errorMessage, endpointsApi } from "@/api";
import type { PlanView } from "@/api";
import { registerList } from "@/lib/freshness";
import { createResourceStore } from "./createResourceStore";

export const useEndpointsStore = createResourceStore("endpoints", endpointsApi);

export const useEndpointPlanStore = defineStore("endpointPlan", () => {
  const plans = ref<Record<string, PlanView>>({});
  const loading = ref(false);
  const error = ref<string | null>(null);

  const inFlight = new Map<string, Promise<void>>();

  /** Always re-reads, one request per slug at a time. A plan already shown refreshes quietly (a
   * failure keeps it) unless `force`, which is a screen that must show the plan's error. */
  function fetchPlan(slug: string, force = false): Promise<void> {
    const running = inFlight.get(slug);
    if (running) return running;
    const loud = force || !plans.value[slug];
    if (loud) {
      loading.value = true;
      error.value = null;
    }
    const read = (async () => {
      try {
        plans.value[slug] = await endpointsApi.plan(slug);
      } catch (e) {
        if (loud) error.value = errorMessage(e);
      } finally {
        if (loud) loading.value = false;
        inFlight.delete(slug);
      }
    })();
    inFlight.set(slug, read);
    return read;
  }

  registerList("endpointPlan", () => {
    for (const slug of Object.keys(plans.value)) void fetchPlan(slug);
  });

  return { plans, loading, error, fetchPlan };
});
