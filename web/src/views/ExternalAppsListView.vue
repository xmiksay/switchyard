<script setup lang="ts">
// External apps: OIDC client registrations `app` authorizations use. `login` (the login IdP) is
// built in and never listed here.
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { enumFacet, scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import EmptyState from "@/components/EmptyState.vue";
import type { Column } from "@/lib/table";
import { externalAppsApi, type ExternalAppView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const { filter, rows } = useListFilter((p, o) => externalAppsApi.page(p, o), {
  facets: [useTagFacet<ExternalAppView>(), scopeFacet<ExternalAppView>(), versionFacet<ExternalAppView>(), enumFacet<ExternalAppView>("client_auth", "client auth", ["secret", "federated"])],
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
  <ListFilters :filter="filter" label="loading external apps">
    <template #empty>
      <EmptyState title="no external apps defined" hint="Delegated authorizations use the built-in login app and need none." />
    </template>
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
