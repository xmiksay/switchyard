<script setup lang="ts">
// Authorizations: how an instance obtains its token. The credential is write-only — only its
// presence, status and expiry are ever shown (I4).
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import { useAuthorizationsStore } from "@/stores/authorizations";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import StatusPill from "@/components/StatusPill.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import type { AuthorizationView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useAuthorizationsStore();
const router = useRouter();
onMounted(() => store.fetchList());

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "kind", label: "kind" },
  { key: "app", label: "app" },
  { key: "status", label: "status" },
  { key: "expires_at", label: "expires" },
];

function open(row: AuthorizationView): void {
  router.push(`/authorizations/${row.slug}/edit`);
}
</script>

<template>
  <PageHeader title="Authorizations" subtitle="delegated (on behalf of the caller), app (client credentials) or a stored token — never shown again.">
    <template #actions>
      <RouterLink to="/authorizations/new" :class="writeButtonClass">new authorization</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="store.loading" label="loading authorizations" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList(true)" />
  <EmptyState v-else-if="store.items.length === 0" title="no authorizations defined" hint="An instance without one sends no credential.">
    <RouterLink to="/authorizations/new" :class="writeButtonClass">new authorization</RouterLink>
  </EmptyState>
  <DataTable v-else :columns="columns" :rows="store.items" :row-key="(r) => r.slug" @row-click="open">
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
  </DataTable>
</template>
