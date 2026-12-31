<script setup lang="ts">
// The run log. `RunsView`/`RunDetailView` are — together with `EndpointPlanView` — the only
// screens showing something a pack.yaml can't: what actually happened, not what was declared.
// A #64 list like the others (`useListFilter` + `ListFilters`), without free text (the run log
// takes no `q`): its filter bar offers `status` (the contract's enum) and `endpoint` (the endpoints
// the log holds, a deleted one too — the facet route); the URL keeps `?status=&endpoint=&offset=`.
import { runsApi, type RunSummaryView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import StatusPill from "@/components/StatusPill.vue";
import ListFilters from "@/components/filters/ListFilters.vue";
import { useListFilter } from "@/composables/useListFilter";
import { listFacet } from "@/lib/facets";
import { runTone } from "@/lib/tone";
import { formatBytes, formatDateTime } from "@/lib/format";
import type { Column } from "@/lib/table";

const { filter, rows } = useListFilter((p, o) => runsApi.page(p, o), {
  // The server parses `endpoint` as a slug: a free value that is none would be a `400`.
  facets: [listFacet("runs", "status"), { ...listFacet("runs", "endpoint"), slug: true }],
  facetRead: runsApi.facet,
  freeText: false,
});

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
  <PageHeader title="Runs" subtitle="Every tool invocation, most recent first." />

  <ListFilters :filter="filter" placeholder="filter by status: or endpoint:" label="loading runs">
    <template #empty>
      <EmptyState
        title="no runs recorded yet"
        hint="Call a tool through /mcp/{endpoint}, /api/v1/{endpoint}/{tool} or a test panel and it will show up here."
      />
    </template>
    <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.id" :row-to="rowTo">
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
  </ListFilters>
</template>
