<script setup lang="ts">
// External apps: OIDC client registrations `app` authorizations use. `login` (the login IdP) is
// built in and never listed here.
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import { useExternalAppsStore } from "@/stores/externalApps";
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
const router = useRouter();
onMounted(() => store.fetchList());

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "issuer", label: "issuer" },
  { key: "client_id", label: "client id" },
  { key: "client_auth", label: "client auth" },
];

function open(row: ExternalAppView): void {
  router.push(`/external-apps/${row.slug}/edit`);
}
</script>

<template>
  <PageHeader title="External Apps" subtitle="OIDC clients for app authorizations. The client secret is never shown again.">
    <template #actions>
      <RouterLink to="/external-apps/new" :class="writeButtonClass">new external app</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="store.loading" label="loading external apps" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList(true)" />
  <EmptyState v-else-if="store.items.length === 0" title="no external apps defined" hint="Delegated authorizations use the built-in login app and need none." />
  <DataTable v-else :columns="columns" :rows="store.items" :row-key="(r) => r.slug" @row-click="open">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-client_auth="{ row }">
      <span class="font-mono text-xs">{{ row.client_auth }}{{ row.client_auth === "secret" && !row.has_client_secret ? " (unset)" : "" }}</span>
    </template>
  </DataTable>
</template>
