<script setup lang="ts">
import { computed, onMounted } from "vue";
import { useCommandsStore } from "@/stores/commands";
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
import type { CommandView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useCommandsStore();
onMounted(() => store.fetchList());

const { filter, rows } = useListFilter(computed(() => store.items), {
  text: (r: CommandView) => [r.slug, r.description ?? "", ...r.script],
  facets: [useTagFacet<CommandView>(), scopeFacet<CommandView>(), versionFacet<CommandView>(), fieldFacet<CommandView>("access", "access", (r) => declaredAccess(r))],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "access", label: "access" },
  { key: "program", label: "first line" },
  { key: "runner", label: "runner labels" },
  { key: "vars", label: "vars" },
  { key: "limits", label: "max duration", class: "text-right" },
  { key: "tags", label: "tags" },
];

function rowTo(row: CommandView): string {
  return `/commands/${row.slug}`;
}
</script>

<template>
  <PageHeader title="Commands" subtitle="shell scripts runners run as tools — parameters only as variables">
    <template #actions>
      <RouterLink to="/commands/new" :class="writeButtonClass">new command</RouterLink>
    </template>
  </PageHeader>

  <LoadingState v-if="store.loading" label="loading commands" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList()" />
  <EmptyState
    v-else-if="store.items.length === 0"
    title="no commands defined"
    hint="A command is a list of shell lines a runner runs with typed parameters as variables, an empty environment and hard limits."
  >
    <RouterLink to="/commands/new" :class="writeButtonClass">new command</RouterLink>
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
    <template #cell-program="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.script[0] }}</span>
    </template>
    <template #cell-runner="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.runner.labels.join(", ") || "any" }}</span>
    </template>
    <template #cell-vars="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ (row.vars ?? []).join(", ") || "—" }}</span>
    </template>
    <template #cell-limits="{ row }">
      <span class="text-ink-dim">{{ row.max_duration_ms / 1000 }} s</span>
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="command" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
