<script setup lang="ts">
// The run log. `RunsView`/`RunDetailView` are — together with `EndpointPlanView` — the only
// screens showing something a pack.yaml can't: what actually happened, not what was declared.
// The filter lives in the route query (`lib/runsQuery`): the view reads it on load and on every
// query change (back/forward included) and refetches; the controls only navigate. The endpoint
// picker offers the endpoints the log holds (the facet route, a deleted endpoint too) plus the
// selected one. The tab's return re-reads a page older than `MIN_RETURN_AGE_MS`, as it stands.
import { computed, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { PAGE_SIZE, useRunsStore } from "@/stores/runs";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import { runTone } from "@/lib/tone";
import { useRefreshOnReturn } from "@/composables/useRefreshOnReturn";
import { formatBytes, formatDateTime } from "@/lib/format";
import type { Column } from "@/lib/table";
import type { RunSummaryView } from "@/api";
import type { Query } from "@/lib/listFilter";
import { RUN_STATUSES, runsFilterFromQuery, runsQuery, type RunsFilter } from "@/lib/runsQuery";

const store = useRunsStore();

const route = useRoute();
const router = useRouter();

watch(
  () => route.query,
  (q) => {
    // A navigation away (to a run) changes the query too; only this list's own route applies.
    if (route.name === "runs") void store.applyFilter(runsFilterFromQuery(q as Query));
  },
  { immediate: true },
);
useRefreshOnReturn(() => store.refreshOnReturn());

const endpointOptions = computed(() => {
  const values = store.endpointValues.map((v) => ({ slug: v.value, label: `${v.value} (${v.count})` }));
  const picked = store.filter.endpoint;
  return picked && !values.some((v) => v.slug === picked) ? [...values, { slug: picked, label: picked }] : values;
});

/** A discrete choice: one history entry, so back undoes it. A filter change starts at page one. */
function go(change: Partial<RunsFilter>): void {
  const next = { ...runsFilterFromQuery(route.query as Query), offset: 0, ...change };
  void router.push({ query: runsQuery(route.query as Query, next) });
}

function selected(e: Event): string {
  return (e.target as HTMLSelectElement).value;
}

const columns: Column[] = [
  { key: "created_at", label: "when" },
  { key: "endpoint_slug", label: "endpoint" },
  { key: "tool_name", label: "tool" },
  { key: "status", label: "status" },
  { key: "calls_made", label: "calls", class: "text-right" },
  { key: "bytes_in", label: "bytes in", class: "text-right" },
  { key: "pages_fetched", label: "pages", class: "text-right" },
];

function rowTo(row: RunSummaryView): string {
  return `/runs/${row.id}`;
}
</script>

<template>
  <PageHeader title="Runs" subtitle="Every tool invocation, most recent first.">
    <template #actions>
      <select
        :value="store.filter.endpoint"
        class="border border-border-strong bg-surface px-2 py-1.5 text-xs text-ink"
        @change="go({ endpoint: selected($event) })"
      >
        <option value="">all endpoints</option>
        <option v-for="ep in endpointOptions" :key="ep.slug" :value="ep.slug">{{ ep.label }}</option>
      </select>
      <select
        :value="store.filter.status"
        class="border border-border-strong bg-surface px-2 py-1.5 text-xs text-ink"
        @change="go({ status: runsFilterFromQuery({ status: selected($event) }).status })"
      >
        <option value="">any status</option>
        <option v-for="s in RUN_STATUSES" :key="s" :value="s">{{ s }}</option>
      </select>
    </template>
  </PageHeader>

  <LoadingState v-if="store.loading" label="loading runs" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList()" />
  <EmptyState
    v-else-if="store.items.length === 0"
    title="no runs recorded yet"
    hint="Call a tool through /mcp/{endpoint}, /api/v1/{endpoint}/{tool} or a test panel and it will show up here."
  />
  <template v-else>
    <DataTable :columns="columns" :rows="store.items" :row-key="(r) => r.id" :row-to="rowTo">
      <template #cell-created_at="{ row }">
        <span class="font-mono text-xs text-ink-dim">{{ formatDateTime(row.created_at) }}</span>
      </template>
      <template #cell-endpoint_slug="{ row }">
        <RouterLink
          v-if="row.endpoint_slug"
          :to="`/endpoints/${row.endpoint_slug}`"
          class="text-read hover:underline"
          @click.stop
        >
          {{ row.endpoint_slug }}
        </RouterLink>
        <span v-else class="text-[11px] tracking-wide text-ink-faint uppercase">{{ row.channel }}</span>
      </template>
      <template #cell-tool_name="{ row }">
        <span class="font-mono text-xs text-ink">{{ row.tool_name }}</span>
      </template>
      <template #cell-status="{ row }">
        <StatusPill :label="row.status" :tone="runTone(row.status, row.outcome)" />
        <span v-if="row.outcome && row.outcome !== 'ok'" class="ml-1.5 text-[11px] text-ink-faint">{{
          row.outcome
        }}</span>
        <span v-if="row.parent_run_id" class="ml-1.5 text-[11px] text-ink-faint">child · {{ row.channel }}</span>
      </template>
      <template #cell-bytes_in="{ row }">
        <span class="text-ink-dim">{{ formatBytes(row.bytes_in) }}</span>
      </template>
    </DataTable>

    <div class="mt-3 flex items-center justify-between text-xs text-ink-faint">
      <span>{{ store.items.length ? `${store.filter.offset + 1}–${store.filter.offset + store.items.length}` : "—" }} of {{ store.total }}</span>
      <div class="flex gap-2">
        <button
          type="button"
          class="border border-border-strong px-2 py-1 uppercase disabled:opacity-40"
          :disabled="store.filter.offset === 0"
          @click="go({ offset: Math.max(0, store.filter.offset - PAGE_SIZE) })"
        >
          prev
        </button>
        <button
          type="button"
          class="border border-border-strong px-2 py-1 uppercase disabled:opacity-40"
          :disabled="!store.hasMore"
          @click="go({ offset: store.filter.offset + PAGE_SIZE })"
        >
          next
        </button>
      </div>
    </div>
  </template>
</template>
