<script setup lang="ts">
// Instances: a service bound to an authorization (or none) and a human-set origin (I5).
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { onMounted } from "vue";
import { useServicesStore } from "@/stores/services";
import { useAuthorizationsStore } from "@/stores/authorizations";
import { enumFacet, scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import EmptyState from "@/components/EmptyState.vue";
import type { Column } from "@/lib/table";
import { instancesApi, type InstanceView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

// The service and authorization facets offer every one (cached lists), not only this page's.
const services = useServicesStore();
const authorizations = useAuthorizationsStore();
onMounted(() => {
  services.fetchList();
  authorizations.fetchList();
});

const { filter, rows } = useListFilter((p, o) => instancesApi.page(p, o), {
  facets: [useTagFacet<InstanceView>(), scopeFacet<InstanceView>(), versionFacet<InstanceView>(), 
    enumFacet<InstanceView>("service", "service", () => [...services.items.map((s) => s.slug), "broken"]),
    enumFacet<InstanceView>("authorization", "authorization", () => [...authorizations.items.map((a) => a.slug), "none"]),
  ],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "service", label: "service" },
  { key: "authorization", label: "authorization" },
  { key: "bound_origin", label: "bound origin" },
  { key: "tags", label: "tags" },
];

function rowTo(row: InstanceView): string {
  return `/instances/${row.slug}/edit`;
}
</script>

<template>
  <PageHeader
    title="Instances"
    subtitle="A service + how its token is obtained. Its methods are the service's api_calls. Human-only writes (I5)."
  >
    <template #actions>
      <RouterLink to="/instances/new" :class="writeButtonClass">new instance</RouterLink>
    </template>
  </PageHeader>

  <ListFilters :filter="filter" label="loading instances">
    <template #empty>
      <EmptyState title="no instances defined" hint="An endpoint lists instances; create one per service and authorization.">
        <RouterLink to="/instances/new" :class="writeButtonClass">new instance</RouterLink>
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
      <span v-if="row.broken" class="text-error" title="Its service was deleted; repair or delete this instance.">broken: service deleted</span>
      <RouterLink v-else :to="`/services/${row.service}`" class="text-read hover:underline" @click.stop>{{ row.service }}</RouterLink>
    </template>
    <template #cell-authorization="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.authorization ?? "none" }}</span>
    </template>
    <template #cell-bound_origin="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.bound_origin }}</span>
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="instance" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
