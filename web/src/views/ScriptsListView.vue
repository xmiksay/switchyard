<script setup lang="ts">
import { computed, onMounted } from "vue";
import { useScriptsStore } from "@/stores/scripts";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { fieldFacet, scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import { accessTone, declaredAccess } from "@/lib/tone";
import type { Column } from "@/lib/table";
import type { ScriptView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useScriptsStore();
onMounted(() => store.fetchList());

const { filter, rows } = useListFilter(computed(() => store.items), {
  text: (r: ScriptView) => [r.slug, r.description ?? "", ...r.instances],
  facets: [useTagFacet<ScriptView>(), scopeFacet<ScriptView>(), versionFacet<ScriptView>(), fieldFacet<ScriptView>("access", "access", (r) => declaredAccess(r))],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "access", label: "access" },
  { key: "instances", label: "instances" },
  { key: "budgets", label: "max calls", class: "text-right" },
  { key: "tags", label: "tags" },
];

function rowTo(row: ScriptView): string {
  return `/scripts/${row.slug}`;
}
</script>

<template>
  <PageHeader
    title="Scripts"
    subtitle="Rune compositions of declared api_calls — never raw HTTP (I1)."
  >
    <template #actions>
      <RouterLink to="/scripts/new" :class="writeButtonClass">new script</RouterLink>
    </template>
  </PageHeader>

  <LoadingState v-if="store.loading" label="loading scripts" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList()" />
  <EmptyState
    v-else-if="store.items.length === 0"
    title="no scripts defined"
    hint="A script folds several api_calls into one model-usable answer."
  >
    <RouterLink to="/scripts/new" :class="writeButtonClass">new script</RouterLink>
  </EmptyState>
  <ListFilters v-else :filter="filter">
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-access="{ row }">
      <StatusPill :label="declaredAccess(row)" :tone="accessTone(declaredAccess(row))" />
    </template>
    <template #cell-instances="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.instances.join(", ") || "—" }}</span>
    </template>
    <template #cell-budgets="{ row }">
      <span class="text-ink-dim">{{ row.budgets.max_calls ?? "—" }}</span>
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="script" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
