<script setup lang="ts">
// Hooks (roadmap Fáze 3): inbound webhooks starting an approved script. Space hooks are the
// admin's; everyone reads them.
import { hooksApi, type HookView } from "@/api";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { enumFacet } from "@/lib/facets";
import { TRIGGER_STATES } from "@/lib/triggers";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import StatusPill from "@/components/StatusPill.vue";
import EmptyState from "@/components/EmptyState.vue";
import type { Column } from "@/lib/table";
import { writeButtonClass } from "@/lib/formStyle";

const { filter, rows } = useListFilter((p, o) => hooksApi.page(p, o), {
  facets: [useTagFacet<HookView>(), enumFacet<HookView>("state", "state", TRIGGER_STATES), enumFacet<HookView>("verify", "verify", ["hmac", "token"])],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "script", label: "script" },
  { key: "state", label: "state" },
  { key: "preset", label: "verify" },
  { key: "tags", label: "tags" },
];
</script>

<template>
  <PageHeader title="Hooks" subtitle="Inbound webhooks: a verified delivery starts an approved script (202, asynchronous).">
    <template #actions>
      <RouterLink to="/hooks/new" :class="writeButtonClass">new hook</RouterLink>
    </template>
  </PageHeader>
  <ListFilters :filter="filter" label="loading hooks">
    <template #empty>
      <EmptyState title="no hooks" hint="A hook gives a sender a URL; each delivery runs its script." />
    </template>
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="(r: HookView) => `/hooks/${r.slug}`">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-script="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.script ?? "—" }}</span></template>
    <template #cell-state="{ row }">
      <StatusPill v-if="row.broken" label="broken" tone="error" />
      <StatusPill v-else :label="row.enabled ? 'enabled' : 'disabled'" :tone="row.enabled ? 'ok' : 'neutral'" />
    </template>
    <template #cell-preset="{ row }"><span class="text-xs text-ink-dim">{{ row.verify.preset }}</span></template>
    <template #cell-tags="{ row }">
      <TagEditor kind="hook" :object-key="row.slug" :tags="row.tags" :item="{}" />
    </template>
  </DataTable>
  </ListFilters>
</template>
