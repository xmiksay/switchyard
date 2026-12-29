<script setup lang="ts">
// Delegation: the MCP clients you consented to (an MCP grant, 2b). Revoking one ends it at once.
import { computed, ref } from "vue";
import { errorMessage, grantsApi } from "@/api";
import type { GrantView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import ListFilters from "@/components/filters/ListFilters.vue";
import { useListFilter } from "@/composables/useListFilter";
import { fieldFacet } from "@/lib/facets";
import { dangerButtonClass } from "@/lib/formStyle";
import { useViewLoad } from "@/composables/useViewLoad";
import { invalidateLists } from "@/lib/freshness";

const grants = ref<GrantView[]>([]);
const { loading, error, load } = useViewLoad((o) => grantsApi.listMcp(o), (v) => (grants.value = v), { loading: true });

async function revoke(id: string): Promise<void> {
  try {
    await grantsApi.revoke(id);
    invalidateLists();
    await load();
  } catch (e) {
    error.value = errorMessage(e);
  }
}


const clientName = (g: GrantView) => g.client_name ?? "unknown client";
const { filter, rows } = useListFilter(computed(() => grants.value), {
  text: (g: GrantView) => [clientName(g), g.id],
  facets: [
    fieldFacet<GrantView>("client", "client", clientName),
    fieldFacet<GrantView>("refreshed", "refreshed", (g) => (g.last_refreshed_at ? "refreshed" : "never")),
  ],
});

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
      <ListFilters v-else :filter="filter" placeholder="filter clients…">
      <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.id">
        <template #cell-client_name="{ row }">
          <span class="font-medium text-ink">{{ clientName(row) }}</span>
        </template>
        <template #cell-actions="{ row }">
          <button type="button" :class="dangerButtonClass" @click.stop="revoke(row.id)">revoke</button>
        </template>
      </DataTable>
      </ListFilters>
    </DetailSection>
  </div>
</template>
