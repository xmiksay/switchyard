<script setup lang="ts">
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import { useCommandsStore } from "@/stores/commands";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import type { CommandView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useCommandsStore();
const router = useRouter();
onMounted(() => store.fetchList());

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "program", label: "program" },
  { key: "env_from", label: "env_from" },
  { key: "limits", label: "max duration", class: "text-right" },
];

function open(row: CommandView): void {
  router.push(`/commands/${row.slug}`);
}
</script>

<template>
  <PageHeader title="Commands" subtitle="programs the server runs as tools — argv without a shell, approved in the space">
    <template #actions>
      <RouterLink to="/commands/new" :class="writeButtonClass">new command</RouterLink>
    </template>
  </PageHeader>

  <LoadingState v-if="store.loading" label="loading commands" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList(true)" />
  <EmptyState
    v-else-if="store.items.length === 0"
    title="no commands defined"
    hint="A command runs an absolute-path program with typed arguments, an empty environment and hard limits."
  >
    <RouterLink to="/commands/new" :class="writeButtonClass">new command</RouterLink>
  </EmptyState>
  <DataTable v-else :columns="columns" :rows="store.items" :row-key="(r) => r.slug" @row-click="open">
    <template #cell-slug="{ row }">
      <span class="font-medium text-ink">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-program="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.argv[0] }}</span>
    </template>
    <template #cell-env_from="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ Object.keys(row.env_from ?? {}).join(", ") || "—" }}</span>
    </template>
    <template #cell-limits="{ row }">
      <span class="text-ink-dim">{{ row.max_duration_ms / 1000 }} s</span>
    </template>
  </DataTable>
</template>
