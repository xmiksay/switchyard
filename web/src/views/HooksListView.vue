<script setup lang="ts">
// Hooks (roadmap Fáze 3): inbound webhooks starting an approved script. Space hooks are the
// admin's; everyone reads them.
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { ApiError, hooksApi } from "@/api";
import type { HookView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import StatusPill from "@/components/StatusPill.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import { writeButtonClass } from "@/lib/formStyle";

const router = useRouter();
const hooks = ref<HookView[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    hooks.value = await hooksApi.list();
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : "request failed";
  } finally {
    loading.value = false;
  }
}
onMounted(load);

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "script", label: "script" },
  { key: "state", label: "state" },
  { key: "preset", label: "verify" },
];
</script>

<template>
  <PageHeader title="Hooks" subtitle="Inbound webhooks: a verified delivery starts an approved script (202, asynchronous).">
    <template #actions>
      <RouterLink to="/hooks/new" :class="writeButtonClass">new hook</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="loading" label="loading hooks" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <EmptyState v-else-if="hooks.length === 0" title="no hooks" hint="A hook gives a sender a URL; each delivery runs its script." />
  <DataTable v-else :columns="columns" :rows="hooks" :row-key="(r) => r.slug" @row-click="(r: HookView) => router.push(`/hooks/${r.slug}`)">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-scope="{ row }"><ScopeBadge :item="row" /></template>
    <template #cell-script="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.script ?? "—" }}</span></template>
    <template #cell-state="{ row }">
      <StatusPill v-if="row.broken" label="broken" tone="error" />
      <StatusPill v-else :label="row.enabled ? 'enabled' : 'disabled'" :tone="row.enabled ? 'ok' : 'neutral'" />
    </template>
    <template #cell-preset="{ row }"><span class="text-xs text-ink-dim">{{ row.verify.preset }}</span></template>
  </DataTable>
</template>
