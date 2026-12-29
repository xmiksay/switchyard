<script setup lang="ts">
// External apps: OIDC client registrations `app` authorizations use. `login` (the login IdP) is
// built in and never listed here.
import { computed, onMounted } from "vue";
import { useExternalAppsStore } from "@/stores/externalApps";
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
import type { Column } from "@/lib/table";
import type { ExternalAppView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useExternalAppsStore();
onMounted(() => store.fetchList());

const { filter, rows } = useListFilter(computed(() => store.items), {
  text: (r: ExternalAppView) => [r.slug, r.issuer, r.client_id],
  facets: [useTagFacet<ExternalAppView>(), scopeFacet<ExternalAppView>(), versionFacet<ExternalAppView>(), fieldFacet<ExternalAppView>("client_auth", "client auth", (r) => r.client_auth)],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "issuer", label: "issuer" },
  { key: "client_id", label: "client id" },
  { key: "client_auth", label: "client auth" },
  { key: "tags", label: "tags" },
];

function rowTo(row: ExternalAppView): string {
  return `/external-apps/${row.slug}/edit`;
}
</script>

<template>
  <PageHeader title="External Apps" subtitle="OIDC clients for app authorizations. The client secret is never shown again.">
    <template #actions>
      <RouterLink to="/external-apps/new" :class="writeButtonClass">new external app</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="store.loading" label="loading external apps" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList()" />
  <EmptyState v-else-if="store.items.length === 0" title="no external apps defined" hint="Delegated authorizations use the built-in login app and need none." />
  <ListFilters v-else :filter="filter">
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-client_auth="{ row }">
      <span class="font-mono text-xs">{{ row.client_auth }}{{ row.client_auth === "secret" && !row.has_client_secret ? " (unset)" : "" }}</span>
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="external_app" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
