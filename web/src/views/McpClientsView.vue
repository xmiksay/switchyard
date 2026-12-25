<script setup lang="ts">
// Delegation: the MCP clients you consented to (an MCP grant, 2b) and whether your personal
// hooks and schedules may act as you (the trigger grant, Fáze 3). Revoking either ends it at once.
import { onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import { ApiError, grantsApi } from "@/api";
import type { GrantView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import { formatDateTime } from "@/lib/format";
import { dangerButtonClass, writeButtonClass } from "@/lib/formStyle";

const route = useRoute();
const grants = ref<GrantView[]>([]);
const triggerGrant = ref<GrantView | null>(null);
const loading = ref(true);
const error = ref<string | null>(null);
const roundFailed = route.query.trigger_grant === "failed";

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    const [mcp, trigger] = await Promise.all([grantsApi.listMcp(), grantsApi.listTrigger()]);
    grants.value = mcp;
    triggerGrant.value = trigger[0] ?? null;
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

/** The grant round is a browser navigation through the identity provider and back. */
async function allowTriggers(): Promise<void> {
  try {
    const { url } = await grantsApi.startTrigger();
    location.href = url;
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
  <PageHeader title="Delegation" subtitle="Who acts on your behalf: MCP clients you approved, and your own hooks and schedules." />
  <LoadingState v-if="loading" label="loading delegation" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <div v-else class="flex flex-col gap-6">
    <DetailSection title="my hooks and schedules may act as me">
      <p class="mb-3 text-xs text-ink-faint">
        Off, a personal trigger whose script reaches a delegated instance cannot be enabled. On,
        its runs delegate as you through this grant (never a space trigger's).
      </p>
      <p v-if="roundFailed" class="mb-3 text-xs text-error">the identity provider did not grant it — try again</p>
      <div v-if="triggerGrant" class="flex items-center gap-4 text-sm">
        <span class="text-ok">allowed</span>
        <span class="text-xs text-ink-faint">since {{ formatDateTime(triggerGrant.created_at) }}</span>
        <button type="button" :class="dangerButtonClass" @click="revoke(triggerGrant.id)">revoke</button>
      </div>
      <button v-else type="button" :class="writeButtonClass" @click="allowTriggers">allow</button>
    </DetailSection>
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
