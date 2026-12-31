<script setup lang="ts">
// Delegation: the MCP clients you consented to (an MCP grant, 2b). Revoking one ends it at once.
import { ref } from "vue";
import { errorMessages, grantsApi } from "@/api";
import { useGrantsStore } from "@/stores/grants";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import type { GrantView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import DetailSection from "@/components/DetailSection.vue";
import EmptyState from "@/components/EmptyState.vue";
import SkillDownload from "@/components/SkillDownload.vue";
import type { Column } from "@/lib/table";
import ListFilters from "@/components/filters/ListFilters.vue";
import { useListFilter } from "@/composables/useListFilter";
import { listFacet } from "@/lib/facets";
import { dangerButtonClass } from "@/lib/formStyle";

const grants = useGrantsStore();
const errors = ref<string[]>([]);

async function revoke(id: string): Promise<void> {
  errors.value = [];
  try {
    await grants.revoke(id);
  } catch (e) {
    errors.value = errorMessages(e);
  }
}

const clientName = (g: GrantView) => g.client_name ?? "unknown client";
// `kind=mcp` is fixed: the server's only grant kind, and the one this page lists.
const { filter, rows } = useListFilter((p, o) => grantsApi.mcp.page(p, o), {
  facets: [listFacet("grants", "client"), listFacet("grants", "refreshed")],
  facetRead: grantsApi.mcp.facet,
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
  <ValidationErrors :errors="errors" />
  <div class="flex flex-col gap-6">
    <DetailSection title="mcp clients">
      <ListFilters :filter="filter" placeholder="filter clients…" label="loading delegation">
      <template #empty>
        <EmptyState title="no MCP clients" hint="A client appears here after you approve it on the consent screen." />
      </template>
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
    <DetailSection title="switchyard skill">
      <SkillDownload />
    </DetailSection>
  </div>
</template>
