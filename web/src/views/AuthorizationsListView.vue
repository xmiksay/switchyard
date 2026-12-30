<script setup lang="ts">
// Authorizations: how an instance obtains its token. The credential is write-only — only its
// presence, status and expiry are ever shown (I4).
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { enumFacet, scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import StatusPill from "@/components/StatusPill.vue";
import EmptyState from "@/components/EmptyState.vue";
import type { Column } from "@/lib/table";
import { authorizationsApi, type AuthorizationView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const { filter, rows } = useListFilter((p, o) => authorizationsApi.page(p, o), {
  facets: [useTagFacet<AuthorizationView>(), scopeFacet<AuthorizationView>(), versionFacet<AuthorizationView>(), enumFacet<AuthorizationView>("kind", "kind", ["delegated", "app", "token"]), enumFacet<AuthorizationView>("status", "status", ["active", "expired", "revoked"])],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "kind", label: "kind" },
  { key: "app", label: "app" },
  { key: "status", label: "status" },
  { key: "expires_at", label: "expires" },
  { key: "tags", label: "tags" },
];

function rowTo(row: AuthorizationView): string {
  return `/authorizations/${row.slug}/edit`;
}
</script>

<template>
  <PageHeader title="Authorizations" subtitle="delegated (on behalf of the caller), app (client credentials) or a stored token — never shown again.">
    <template #actions>
      <RouterLink to="/authorizations/new" :class="writeButtonClass">new authorization</RouterLink>
    </template>
  </PageHeader>
  <ListFilters :filter="filter" label="loading authorizations">
    <template #empty>
      <EmptyState title="no authorizations defined" hint="An instance without one sends no credential.">
        <RouterLink to="/authorizations/new" :class="writeButtonClass">new authorization</RouterLink>
      </EmptyState>
    </template>
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-kind="{ row }">
      <span class="font-mono text-xs">{{ row.kind }}{{ row.flow ? ` / ${row.flow}` : "" }}</span>
    </template>
    <template #cell-app="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.app ?? (row.has_credential ? "stored token" : "token (unset)") }}</span>
    </template>
    <template #cell-status="{ row }">
      <StatusPill :label="row.status" :tone="row.status === 'active' ? 'ok' : 'error'" />
    </template>
    <template #cell-expires_at="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.expires_at ?? "—" }}</span>
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="authorization" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
