<script setup lang="ts">
// Agent memories with something to review (#65): every agent whose memory the caller may write
// that holds unread changes or a file merged from concurrent runs (`GET /api/memory/unread`, the
// same cached value as the agents row's nav badge). Each leads to the agent's memory section,
// where the changes are read, diffed and acknowledged and a conflict is resolved by saving.
import { useMemoryUnreadStore } from "@/stores/memoryUnread";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import LoadingState from "@/components/LoadingState.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import type { Column } from "@/lib/table";

const store = useMemoryUnreadStore();
void store.fetch();

const columns: Column[] = [
  { key: "slug", label: "agent" },
  { key: "scope", label: "scope" },
  { key: "unread", label: "unread changes", class: "text-right" },
  { key: "conflicts", label: "conflicts", class: "text-right" },
];
const rowTo = (a: { slug: string }) => `/agents/${a.slug}#memory`;
</script>

<template>
  <PageHeader title="Memory" subtitle="agent memories with unread changes or conflicts — the ones you may change" />
  <LoadingState v-if="store.loading && store.unread.agents.length === 0" label="loading memory" />
  <ErrorState v-else-if="store.error && store.unread.agents.length === 0" :message="store.error" @retry="store.fetch()" />
  <EmptyState v-else-if="store.unread.agents.length === 0" title="nothing to review" hint="No agent memory you may change has unread changes or a conflict." />
  <DataTable v-else :columns="columns" :rows="store.unread.agents" :row-key="(a) => a.slug" :row-to="rowTo">
    <template #cell-slug="{ row }">
      <span class="font-mono text-read">{{ row.slug }}</span>
    </template>
    <template #cell-scope="{ row }">
      <ScopeBadge :item="row" />
    </template>
    <template #cell-conflicts="{ row }">
      <span :class="row.conflicts > 0 ? 'text-error' : 'text-ink-faint'">{{ row.conflicts }}</span>
    </template>
  </DataTable>
</template>
