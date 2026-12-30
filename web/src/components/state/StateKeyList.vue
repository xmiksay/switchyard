<script setup lang="ts">
// One partition's keys (#81) under the list contract (#64): search, namespace / mode (/ origin in
// a draft layer) facets and the server's paging, all in the URL; `sort` and `order` too. Never a
// value — a row opens the entry. `partition` is the parent's URL key; the read sends it.
import { computed, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { stateApi, type StateKeyView } from "@/api";
import ListFilters from "@/components/filters/ListFilters.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import StatusPill from "@/components/StatusPill.vue";
import { useListFilter } from "@/composables/useListFilter";
import { enumFacet, fieldFacet } from "@/lib/facets";
import { fieldClass, ghostButtonClass } from "@/lib/formStyle";
import { formatDateTime } from "@/lib/format";
import { relativeExpiry } from "@/lib/expiring";
import { entryRoute, sortFromQuery, STATE_SORTS } from "@/lib/state";
import type { Column } from "@/lib/table";

const props = defineProps<{ partition: string; draft: boolean }>();
const route = useRoute();
const router = useRouter();
const sorting = computed(() => sortFromQuery(route.query));

const facets = [
  fieldFacet<StateKeyView>("namespace", "namespace", (r) => r.namespace),
  enumFacet<StateKeyView>("mode", "mode", ["value", "hash"]),
  ...(props.draft ? [enumFacet<StateKeyView>("origin", "origin", ["own", "inherited"])] : []),
];
const { filter, rows, load } = useListFilter((p, o) => stateApi.page(props.partition, { ...p, ...sorting.value.params }, o), {
  facets,
});
// The parent keys this list by partition, so only the sort changes under it.
watch(
  () => [sorting.value.sort, sorting.value.order],
  () => void load(),
);

function setSort(next: { sort?: string; order?: string }): void {
  const s = { sort: sorting.value.sort, order: sorting.value.order, ...next };
  // A new order starts at the first page.
  const query = { ...route.query, offset: undefined, sort: s.sort === "namespace" ? undefined : s.sort, order: s.order === "desc" ? "desc" : undefined };
  void router.push({ query });
}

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
    <div class="mb-3 flex items-center gap-2 text-xs text-ink-dim">
      <label for="state-sort">sort by</label>
      <select
        id="state-sort"
        :value="sorting.sort"
        class="max-w-40"
        :class="fieldClass"
        @change="setSort({ sort: ($event.target as HTMLSelectElement).value })"
      >
        <option v-for="s in STATE_SORTS" :key="s" :value="s">{{ s.replace('_at', '').replace('_', ' ') }}</option>
      </select>
      <button type="button" :class="ghostButtonClass" @click="setSort({ order: sorting.order === 'asc' ? 'desc' : 'asc' })">
        {{ sorting.order === "asc" ? "ascending" : "descending" }}
      </button>
    </div>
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
