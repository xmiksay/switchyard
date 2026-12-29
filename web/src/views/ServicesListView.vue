<script setup lang="ts">
import { computed, onMounted } from "vue";
import { useServicesStore } from "@/stores/services";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import type { ServiceView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useServicesStore();
onMounted(() => store.fetchList());

const { filter, rows } = useListFilter(computed(() => store.items), {
  text: (r: ServiceView) => [r.slug, r.base_url],
  facets: [useTagFacet<ServiceView>(), scopeFacet<ServiceView>(), versionFacet<ServiceView>()],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "base_url", label: "base url" },
  { key: "origin_allowlist", label: "allowlist" },
  { key: "max_concurrency", label: "concurrency", class: "text-right" },
  { key: "max_response_bytes", label: "max bytes", class: "text-right" },
  { key: "tags", label: "tags" },
];

function rowTo(row: ServiceView): string {
  return `/services/${row.slug}`;
}
</script>

<template>
  <PageHeader title="Services" subtitle="Upstream APIs — base URL, allowlisted origins, transport limits.">
    <template #actions>
      <RouterLink to="/services/new" :class="writeButtonClass">new service</RouterLink>
    </template>
  </PageHeader>

  <LoadingState v-if="store.loading" label="loading services" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList()" />
  <EmptyState
    v-else-if="store.items.length === 0"
    title="no services defined"
    hint="Services are the upstream APIs an api_call points at. Import a pack or add one to get started."
  >
    <RouterLink to="/services/new" :class="writeButtonClass">new service</RouterLink>
  </EmptyState>
  <ListFilters v-else :filter="filter">
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-base_url="{ row }">
      <span class="text-ink-dim">{{ row.base_url }}</span>
    </template>
    <template #cell-origin_allowlist="{ row }">
      <span class="text-xs text-ink-faint">{{ row.origin_allowlist.length }} origin(s)</span>
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="service" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
