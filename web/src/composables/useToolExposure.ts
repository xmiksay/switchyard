// Derives "which endpoints expose this api_call/script, as what tool" by cross-referencing the
// endpoints list against each endpoint's already-resolved plan. An api_call is exposed as a
// method of every listed instance over its service (minus the write ceiling), which only
// `resolve::build_plan` decides — so the honest way to answer it client-side is to fetch every
// endpoint's plan and look for a tool whose target matches. A plain composable rather than a store: it holds no state of its own, only derives from
// `useEndpointsStore`/`useEndpointPlanStore`.
import { computed, getCurrentScope } from "vue";
import { useEndpointsStore, useEndpointPlanStore } from "@/stores/endpoints";
import type { ToolView } from "@/api";

export interface ToolExposure {
  endpointSlug: string;
  tool: ToolView;
}

export function useToolExposure(kind: "api_call" | "script", targetSlug: () => string) {
  const targetKind = kind === "api_call" ? "method" : "script";
  const endpoints = useEndpointsStore();
  const plans = useEndpointPlanStore();

  // The plans are read after an `await` (or from a retry button), outside the view's scope: run
  // the reads in it, so the view holds what it shows — and only while it is mounted.
  const scope = getCurrentScope();
  function held(read: () => Promise<void>): Promise<void> {
    if (!scope) return read();
    return scope.active ? (scope.run(read) ?? Promise.resolve()) : Promise.resolve();
  }

  async function load(): Promise<void> {
    await held(() => endpoints.fetchList());
    await Promise.all(endpoints.items.map((ep) => held(() => plans.fetchPlan(ep.slug))));
  }

  const exposures = computed<ToolExposure[]>(() => {
    const slug = targetSlug();
    const result: ToolExposure[] = [];
    for (const ep of endpoints.items) {
      const plan = plans.plans[ep.slug];
      if (!plan) continue;
      for (const tool of plan.tools) {
        if (tool.target_kind === targetKind && tool.target_slug === slug) {
          result.push({ endpointSlug: ep.slug, tool });
        }
      }
    }
    return result;
  });

  return { load, exposures, loading: computed(() => endpoints.loading || plans.loading) };
}
