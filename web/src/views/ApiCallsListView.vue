<script setup lang="ts">
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { listFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import EmptyState from "@/components/EmptyState.vue";
import StatusPill from "@/components/StatusPill.vue";
import { accessTone } from "@/lib/tone";
import type { Column } from "@/lib/table";
import { apiCallsApi, type ApiCallView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

// `service` and `method` are open-valued: the values the whole list carries (#80).
const { filter, rows } = useListFilter((p, o) => apiCallsApi.page(p, o), {
  facets: [
    useTagFacet<ApiCallView>(),
    listFacet("api_calls", "scope"),
    listFacet("api_calls", "version"),
    listFacet("api_calls", "service"),
    listFacet("api_calls", "method"),
    listFacet("api_calls", "access"),
  ],
  facetRead: apiCallsApi.facet,
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "service", label: "service" },
  { key: "method", label: "method" },
  { key: "path_template", label: "path" },
  { key: "access", label: "access" },
  { key: "tags", label: "tags" },
];

function rowTo(row: ApiCallView): string {
  return `/api-calls/${row.slug}`;
}
</script>

<template>
  <PageHeader title="Api Calls" subtitle="Curated HTTP calls — one exact request shape each, ready to become a tool.">
    <template #actions>
      <RouterLink to="/api-calls/new" :class="writeButtonClass">new api call</RouterLink>
    </template>
  </PageHeader>

  <ListFilters :filter="filter" label="loading api calls">
    <template #empty>
      <EmptyState
        title="no api calls defined"
        hint="An api_call is one HTTP request shape — method, URL template, params and a projection."
      >
        <RouterLink to="/api-calls/new" :class="writeButtonClass">new api call</RouterLink>
      </EmptyState>
    </template>
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-service="{ row }">
      <RouterLink :to="`/services/${row.service}`" class="text-read hover:underline" @click.stop>
        {{ row.service }}
      </RouterLink>
    </template>
    <template #cell-method="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.method }}</span>
    </template>
    <template #cell-path_template="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.path_template }}</span>
    </template>
    <template #cell-access="{ row }">
      <StatusPill :label="row.access" :tone="accessTone(row.access)" />
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="api_call" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
