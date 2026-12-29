<script setup lang="ts">
// Hooks (roadmap Fáze 3): inbound webhooks starting an approved script. Space hooks are the
// admin's; everyone reads them.
import { computed, onMounted, ref } from "vue";
import { hooksApi } from "@/api";
import type { HookView } from "@/api";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { fieldFacet } from "@/lib/facets";
import { triggerState } from "@/lib/triggers";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import StatusPill from "@/components/StatusPill.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import { writeButtonClass } from "@/lib/formStyle";
import { useLatestLoad } from "@/composables/useLatestLoad";
import { useRefreshOnReturn } from "@/composables/useRefreshOnReturn";

const hooks = ref<HookView[]>([]);
const { loading, error, load } = useLatestLoad(() => hooksApi.list(), (v) => (hooks.value = v), { loading: true });
useRefreshOnReturn(() => load(true));
onMounted(() => load());

const { filter, rows } = useListFilter(computed(() => hooks.value), {
  text: (r: HookView) => [r.slug, r.script ?? "", r.description ?? ""],
  facets: [useTagFacet<HookView>(), fieldFacet<HookView>("state", "state", triggerState), fieldFacet<HookView>("verify", "verify", (r) => r.verify.preset)],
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
  <LoadingState v-if="loading" label="loading hooks" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <EmptyState v-else-if="hooks.length === 0" title="no hooks" hint="A hook gives a sender a URL; each delivery runs its script." />
  <ListFilters v-else :filter="filter">
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="(r: HookView) => `/hooks/${r.slug}`">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-script="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.script ?? "—" }}</span></template>
    <template #cell-state="{ row }">
      <StatusPill v-if="row.broken" label="broken" tone="error" />
      <StatusPill v-else :label="row.enabled ? 'enabled' : 'disabled'" :tone="row.enabled ? 'ok' : 'neutral'" />
    </template>
    <template #cell-preset="{ row }"><span class="text-xs text-ink-dim">{{ row.verify.preset }}</span></template>
    <template #cell-tags="{ row }">
      <TagEditor kind="hook" :object-key="row.slug" :tags="row.tags" :item="{}" @saved="load(true)" />
    </template>
  </DataTable>
  </ListFilters>
</template>
