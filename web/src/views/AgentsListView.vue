<script setup lang="ts">
// Agents (Fáze 7): oneshot Claude Code packages that run on a runner with a prepared workspace
// and reach switchyard endpoints over MCP with a run token.
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { enumFacet, fieldFacet, scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import EmptyState from "@/components/EmptyState.vue";
import type { Column } from "@/lib/table";
import { agentsApi, type AgentView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const { filter, rows } = useListFilter((p, o) => agentsApi.page(p, o), {
  facets: [useTagFacet<AgentView>(), scopeFacet<AgentView>(), versionFacet<AgentView>(), enumFacet<AgentView>("mode", "mode", ["oneshot", "session"]), fieldFacet<AgentView>("model", "model", (r) => r.model)],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "model", label: "model" },
  { key: "endpoints", label: "endpoints" },
  { key: "budget", label: "budget / run", class: "text-right" },
  { key: "tags", label: "tags" },
];

function rowTo(row: AgentView): string {
  return `/agents/${row.slug}`;
}
</script>

<template>
  <PageHeader title="Agents" subtitle="Claude Code on a runner — a prepared workspace, switchyard endpoints, a typed result">
    <template #actions>
      <RouterLink to="/agents/new" :class="writeButtonClass">new agent</RouterLink>
    </template>
  </PageHeader>
  <ListFilters :filter="filter" label="loading agents">
    <template #empty>
      <EmptyState
        title="no agents defined"
        hint="An agent runs Claude Code once on a runner: a prompt, skills and subagents, checkouts, and a JSON result checked against its schema."
      >
        <RouterLink to="/agents/new" :class="writeButtonClass">new agent</RouterLink>
      </EmptyState>
    </template>
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-scope="{ row }"><ScopeBadge :item="row" /></template>
    <template #cell-model="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.model }}</span></template>
    <template #cell-endpoints="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ (row.endpoints ?? []).join(", ") || "—" }}</span>
    </template>
    <template #cell-budget="{ row }"><span class="text-ink-dim">${{ row.max_budget_usd }}</span></template>
    <template #cell-tags="{ row }">
      <TagEditor kind="agent" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
