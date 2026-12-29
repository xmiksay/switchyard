<script setup lang="ts">
import { computed, onMounted } from "vue";
import { useEndpointsStore } from "@/stores/endpoints";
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
import { accessTone } from "@/lib/tone";
import type { Column } from "@/lib/table";
import type { EndpointView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useEndpointsStore();
onMounted(() => store.fetchList());

const { filter, rows } = useListFilter(computed(() => store.items), {
  text: (r: EndpointView) => [r.slug, r.instructions ?? ""],
  facets: [useTagFacet<EndpointView>(), scopeFacet<EndpointView>(), versionFacet<EndpointView>(), fieldFacet<EndpointView>("enabled", "enabled", (r) => (r.enabled ? "enabled" : "disabled")), fieldFacet<EndpointView>("ceiling", "write ceiling", (r) => r.write_ceiling)],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "items", label: "items" },
  { key: "write_ceiling", label: "write ceiling" },
  { key: "enabled", label: "enabled" },
  { key: "tags", label: "tags" },
];

function rowTo(row: EndpointView): string {
  return `/endpoints/${row.slug}`;
}
</script>

<template>
  <PageHeader
    title="Endpoints"
    subtitle="MCP-shaped views over the definitions above — POST /mcp/{slug} serves exactly what a plan resolves."
  >
    <template #actions>
      <RouterLink to="/endpoints/new" :class="writeButtonClass">new endpoint</RouterLink>
    </template>
  </PageHeader>

  <LoadingState v-if="store.loading" label="loading endpoints" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList()" />
  <EmptyState
    v-else-if="store.items.length === 0"
    title="no endpoints defined"
    hint="An endpoint lists instances, scripts, commands, skills and nested endpoints and exposes them as tools at /mcp/{slug}."
  >
    <RouterLink to="/endpoints/new" :class="writeButtonClass">new endpoint</RouterLink>
  </EmptyState>
  <ListFilters v-else :filter="filter">
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-items="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.items.map((i) => ("instance" in i ? i.instance : "endpoint" in i ? `${i.endpoint} (endpoint)` : "command" in i ? `${i.command} (command)` : `${i.script} (script)`)).join(", ") || "—" }}</span>
    </template>
    <template #cell-write_ceiling="{ row }">
      <StatusPill :label="row.write_ceiling" :tone="accessTone(row.write_ceiling)" />
    </template>
    <template #cell-enabled="{ row }">
      <StatusPill :label="row.enabled ? 'enabled' : 'disabled'" :tone="row.enabled ? 'ok' : 'neutral'" />
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="endpoint" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
