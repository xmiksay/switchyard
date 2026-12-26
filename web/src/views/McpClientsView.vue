<script setup lang="ts">
// Delegation: the MCP clients you consented to (an MCP grant, 2b). Revoking one ends it at once.
import { onMounted, ref } from "vue";
import { ApiError, grantsApi } from "@/api";
import type { GrantView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import { dangerButtonClass } from "@/lib/formStyle";

const grants = ref<GrantView[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    grants.value = await grantsApi.listMcp();
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : "request failed";
  } finally {
    loading.value = false;
  }
}

async function revoke(id: string): Promise<void> {
  try {
    await grantsApi.revoke(id);
    await load();
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : "request failed";
  }
}

onMounted(load);

const columns: Column[] = [
  { key: "client_name", label: "client" },
  { key: "created_at", label: "consented" },
  { key: "last_refreshed_at", label: "last refreshed" },
  { key: "actions", label: "" },
];
</script>

<template>
  <PageHeader title="Delegation" subtitle="Who acts on your behalf: the MCP clients you approved." />
  <LoadingState v-if="loading" label="loading delegation" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <div v-else class="flex flex-col gap-6">
    <DetailSection title="mcp clients">
      <EmptyState v-if="grants.length === 0" title="no MCP clients" hint="A client appears here after you approve it on the consent screen." />
      <DataTable v-else :columns="columns" :rows="grants" :row-key="(r) => r.id">
        <template #cell-client_name="{ row }">
          <span class="font-medium text-ink">{{ row.client_name ?? "unknown client" }}</span>
        </template>
        <template #cell-actions="{ row }">
          <button type="button" :class="dangerButtonClass" @click.stop="revoke(row.id)">revoke</button>
        </template>
      </DataTable>
    </DetailSection>
  </div>
</template>
