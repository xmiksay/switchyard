<script setup lang="ts">
// Errors › state (#67, #88): objects broken now — definitions that fail to plan or break a pack
// rule, instances whose service is gone, triggers with problems, runners offline, refused for their
// protocol or with an expired token (a definition the store failed to check shows as
// `check_failed` until the next read). Each links to its own
// page, where it is repaired; once fixed it leaves the list by itself. Filtered, sorted and paged
// by the server (#64).
import { errorsApi, type ErrorStateItem } from "@/api";
import ListFilters from "@/components/filters/ListFilters.vue";
import ListSort from "@/components/filters/ListSort.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import StatusPill from "@/components/StatusPill.vue";
import TagChips from "@/components/tags/TagChips.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { useListSort } from "@/composables/useListSort";
import { listFacet } from "@/lib/facets";
import { formatDateTime } from "@/lib/format";
import { CODE_LABELS, codeTone, STATE_SORT, stateKindLabel, stateLink } from "@/lib/errors";
import type { Column } from "@/lib/table";

const { sorting, set: setSort } = useListSort(STATE_SORT);
const { filter, rows } = useListFilter((p, o) => errorsApi.state(p, o), {
  facets: [
    useTagFacet<ErrorStateItem>(),
    listFacet("errors/state", "kind", "kind", stateKindLabel),
    listFacet("errors/state", "scope"),
    listFacet("errors/state", "code", "problem", (c) => CODE_LABELS[c as ErrorStateItem["code"]] ?? c),
    // The badge kind an item counts on — what a nav badge links here with (an agent's memory
    // conflict counts on `agent`).
    listFacet("errors/state", "target", "target", stateKindLabel),
  ],
  params: () => sorting.value.params,
});

const columns: Column[] = [
  { key: "name", label: "name" },
  { key: "kind", label: "kind" },
  { key: "scope", label: "scope" },
  { key: "code", label: "problem" },
  { key: "since", label: "since" },
  { key: "tags", label: "tags" },
];
</script>

<template>
  <ListFilters :filter="filter" placeholder="filter by name or message…" label="loading broken state">
    <template #empty>
      <EmptyState title="nothing is broken" hint="Every definition plans and keeps the pack rules, every instance has its service, every trigger is fine and every runner is connected." />
    </template>
    <ListSort id="errors-state-sort" :sorts="STATE_SORT.sorts" :sort="sorting.sort" :order="sorting.order" @set="setSort" />
    <DataTable :columns="columns" :rows="rows" :row-key="(r) => `${r.kind}:${r.key}:${r.code}`">
      <template #cell-name="{ row }">
        <RouterLink :to="stateLink(row)" class="font-mono text-read hover:underline">{{ row.name }}</RouterLink>
      </template>
      <template #cell-kind="{ row }">
        <span class="text-xs">{{ stateKindLabel(row.kind) }}</span>
      </template>
      <template #cell-scope="{ row }">
        <ScopeBadge :item="row" />
      </template>
      <template #cell-code="{ row }">
        <div class="flex flex-col gap-1">
          <StatusPill :label="CODE_LABELS[row.code]" :tone="codeTone(row.code)" class="self-start" />
          <span class="text-xs break-words text-ink-dim">{{ row.message }}</span>
        </div>
      </template>
      <template #cell-since="{ row }">
        <span class="text-xs text-ink-dim">{{ row.since ? formatDateTime(row.since) : "—" }}</span>
      </template>
      <template #cell-tags="{ row }">
        <TagChips :tags="row.tags" />
      </template>
    </DataTable>
  </ListFilters>
</template>
