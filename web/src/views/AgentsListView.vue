<script setup lang="ts">
// Agents (Fáze 7): oneshot Claude Code packages that run on a runner with a prepared workspace
// and reach switchyard endpoints over MCP with a run token.
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import { useAgentsStore } from "@/stores/agents";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import type { AgentView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useAgentsStore();
const router = useRouter();
onMounted(() => store.fetchList());

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "model", label: "model" },
  { key: "endpoints", label: "endpoints" },
  { key: "budget", label: "budget / run", class: "text-right" },
];

function open(row: AgentView): void {
  router.push(`/agents/${row.slug}`);
}
</script>

<template>
  <PageHeader title="Agents" subtitle="Claude Code on a runner — a prepared workspace, switchyard endpoints, a typed result">
    <template #actions>
      <RouterLink to="/agents/new" :class="writeButtonClass">new agent</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="store.loading" label="loading agents" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList(true)" />
  <EmptyState
    v-else-if="store.items.length === 0"
    title="no agents defined"
    hint="An agent runs Claude Code once on a runner: a prompt, skills and subagents, checkouts, and a JSON result checked against its schema."
  >
    <RouterLink to="/agents/new" :class="writeButtonClass">new agent</RouterLink>
  </EmptyState>
  <DataTable v-else :columns="columns" :rows="store.items" :row-key="(r) => r.slug" @row-click="open">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-scope="{ row }"><ScopeBadge :item="row" /></template>
    <template #cell-model="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.model }}</span></template>
    <template #cell-endpoints="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ (row.endpoints ?? []).join(", ") || "—" }}</span>
    </template>
    <template #cell-budget="{ row }"><span class="text-ink-dim">${{ row.max_budget_usd }}</span></template>
  </DataTable>
</template>
