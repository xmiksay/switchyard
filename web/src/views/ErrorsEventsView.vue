<script setup lang="ts">
// Errors › events (#67): what failed — runs (not cancelled ones), refused or missed schedule
// firings, failed or refused hook deliveries. A run links to its detail; a firing to its schedule
// and a delivery to its hook, each also to the run it started. They leave the list with
// retention (`SY_RETENTION_DAYS`). Filtered, sorted (by time only) and paged by the server (#64);
// `target` is the kind a nav badge counts the event on, so a badge lands here filtered by it.
import { errorsApi, type ErrorEventItem } from "@/api";
import ListFilters from "@/components/filters/ListFilters.vue";
import ListSort from "@/components/filters/ListSort.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import StatusPill from "@/components/StatusPill.vue";
import { useListFilter } from "@/composables/useListFilter";
import { useListSort } from "@/composables/useListSort";
import { enumFacet, scopeFacet } from "@/lib/facets";
import { formatDateTime } from "@/lib/format";
import { EVENT_KIND_LABELS, EVENT_KINDS, EVENT_STATUSES, EVENT_TARGETS, EVENTS_SORT, eventContext, eventLinks, eventTone } from "@/lib/errors";
import type { Column } from "@/lib/table";

const { sorting, set: setSort } = useListSort(EVENTS_SORT);
const { filter, rows } = useListFilter((p, o) => errorsApi.events(p, o), {
  facets: [
    enumFacet<ErrorEventItem>("kind", "kind", EVENT_KINDS, (k) => EVENT_KIND_LABELS[k as ErrorEventItem["kind"]]),
    enumFacet<ErrorEventItem>("target", "target", EVENT_TARGETS),
    scopeFacet<ErrorEventItem>(),
    enumFacet<ErrorEventItem>("status", "status", EVENT_STATUSES),
  ],
  params: () => sorting.value.params,
});

const columns: Column[] = [
  { key: "at", label: "when" },
  { key: "subject", label: "what" },
  { key: "scope", label: "scope" },
  { key: "status", label: "error" },
  { key: "links", label: "" },
];
</script>

<template>
  <p class="mb-3 text-xs text-ink-faint">Events leave this list by themselves once retention removes them.</p>
  <ListFilters :filter="filter" placeholder="filter by target, tool or message…" label="loading failures">
    <template #empty>
      <EmptyState title="nothing failed" hint="No failed run, refused or missed firing or failed delivery within retention." />
    </template>
    <ListSort id="errors-events-sort" :sorts="EVENTS_SORT.sorts" :sort="sorting.sort" :order="sorting.order" :orders="['oldest first', 'newest first']" @set="setSort" />
    <DataTable :columns="columns" :rows="rows" :row-key="(r) => `${r.kind}:${r.id}`">
      <template #cell-at="{ row }">
        <span class="font-mono text-xs text-ink-dim">{{ formatDateTime(row.at) }}</span>
      </template>
      <template #cell-subject="{ row }">
        <div class="flex flex-col gap-0.5">
          <span><span class="text-ink-faint">{{ EVENT_KIND_LABELS[row.kind] }}</span> <span class="font-mono text-ink">{{ row.subject }}</span></span>
          <span v-if="eventContext(row)" class="text-xs text-ink-faint">{{ eventContext(row) }}</span>
        </div>
      </template>
      <template #cell-scope="{ row }">
        <ScopeBadge :item="row" />
      </template>
      <template #cell-status="{ row }">
        <div class="flex flex-col gap-1">
          <span class="flex items-center gap-2">
            <StatusPill :label="row.status" :tone="eventTone(row.status)" />
            <span v-if="row.code" class="font-mono text-xs text-ink-dim">{{ row.code }}</span>
          </span>
          <span v-if="row.message" class="text-xs break-words text-ink-dim">{{ row.message }}</span>
        </div>
      </template>
      <template #cell-links="{ row }">
        <span class="flex flex-wrap justify-end gap-3">
          <RouterLink v-for="link in eventLinks(row)" :key="link.label" :to="link.to" class="text-xs text-read hover:underline">{{ link.label }}</RouterLink>
        </span>
      </template>
    </DataTable>
  </ListFilters>
</template>
