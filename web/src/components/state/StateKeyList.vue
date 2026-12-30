<script setup lang="ts">
// One partition's keys (#81) under the list contract (#64): search, namespace / mode (/ origin in
// a draft layer) facets and the server's paging, all in the URL; `sort` and `order` too. Never a
// value — a row opens the entry. `partition` is the parent's URL key; the read sends it.
import { stateApi, type StateKeyView } from "@/api";
import ListFilters from "@/components/filters/ListFilters.vue";
import ListSort from "@/components/filters/ListSort.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import StatusPill from "@/components/StatusPill.vue";
import { useListFilter } from "@/composables/useListFilter";
import { useListSort } from "@/composables/useListSort";
import { enumFacet, fieldFacet } from "@/lib/facets";
import { formatDateTime } from "@/lib/format";
import { relativeExpiry } from "@/lib/expiring";
import { entryRoute, STATE_SORT } from "@/lib/state";
import type { Column } from "@/lib/table";

const props = defineProps<{ partition: string; draft: boolean }>();
const { sorting, set: setSort } = useListSort(STATE_SORT);

const facets = [
  fieldFacet<StateKeyView>("namespace", "namespace", (r) => r.namespace),
  enumFacet<StateKeyView>("mode", "mode", ["value", "hash"]),
  ...(props.draft ? [enumFacet<StateKeyView>("origin", "origin", ["own", "inherited"])] : []),
];
const { filter, rows } = useListFilter((p, o) => stateApi.page(props.partition, p, o), {
  facets,
  params: () => sorting.value.params,
});

const columns: Column[] = [
  { key: "namespace", label: "namespace" },
  { key: "key", label: "key" },
  { key: "mode", label: "mode" },
  { key: "version", label: "version", class: "text-right" },
  { key: "expires_at", label: "expires" },
  { key: "updated_at", label: "updated" },
];
const rowTo = (r: StateKeyView) => entryRoute({ partition: props.partition, namespace: r.namespace, key: r.key });
</script>

<template>
  <ListFilters :filter="filter" placeholder="filter by namespace or key…" label="loading state">
    <template #empty>
      <EmptyState title="no state" hint="Nothing stored in this partition yet: a script's state_set writes here, or add a key." />
    </template>
    <ListSort
      id="state-sort"
      :sorts="STATE_SORT.sorts"
      :sort="sorting.sort"
      :order="sorting.order"
      :label="(s) => s.replace('_at', '').replace('_', ' ')"
      @set="setSort"
    />
    <DataTable :columns="columns" :rows="rows" :row-key="(r) => `${r.namespace}\u0000${r.key}`" :row-to="rowTo">
      <template #cell-namespace="{ row }">
        <span class="font-mono text-xs">{{ row.namespace }}</span>
      </template>
      <template #cell-key="{ row }">
        <span class="font-mono text-xs text-ink">{{ row.key }}</span>
        <span v-if="row.inherited" class="ml-2 text-[10px] tracking-wide text-ink-faint uppercase" title="the space's entry, read through">inherited</span>
      </template>
      <template #cell-mode="{ row }">
        <StatusPill :label="row.mode" :tone="row.mode === 'hash' ? 'partial' : 'neutral'" />
      </template>
      <template #cell-expires_at="{ row }">
        <span class="text-xs text-ink-dim" :title="row.expires_at ? formatDateTime(row.expires_at) : undefined">
          {{ row.expires_at ? relativeExpiry(row.expires_at, Date.now()) : "never" }}
        </span>
      </template>
      <template #cell-updated_at="{ row }">
        <span class="text-xs text-ink-dim">{{ formatDateTime(row.updated_at) }}</span>
      </template>
    </DataTable>
  </ListFilters>
</template>
