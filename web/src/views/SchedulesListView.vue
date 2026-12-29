<script setup lang="ts">
// Schedules (roadmap Fáze 3): cron triggers starting an approved script. No catch-up after an
// outage; an overlapping firing is skipped.
import { computed, onMounted, ref } from "vue";
import { schedulesApi } from "@/api";
import type { ScheduleView } from "@/api";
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
import { formatDateTime } from "@/lib/format";
import { writeButtonClass } from "@/lib/formStyle";
import { useLatestLoad } from "@/composables/useLatestLoad";
import { useRefreshOnReturn } from "@/composables/useRefreshOnReturn";

const schedules = ref<ScheduleView[]>([]);
const { loading, error, load } = useLatestLoad(() => schedulesApi.list(), (v) => (schedules.value = v), { loading: true });
useRefreshOnReturn(() => load(true));
onMounted(() => load());

const { filter, rows } = useListFilter(computed(() => schedules.value), {
  text: (r: ScheduleView) => [r.slug, r.script ?? "", r.description ?? "", r.cron],
  facets: [useTagFacet<ScheduleView>(), fieldFacet<ScheduleView>("state", "state", triggerState), fieldFacet<ScheduleView>("timezone", "time zone", (r) => r.timezone)],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "script", label: "script" },
  { key: "cron", label: "cron" },
  { key: "state", label: "state" },
  { key: "next_run_at", label: "next" },
  { key: "tags", label: "tags" },
];
</script>

<template>
  <PageHeader title="Schedules" subtitle="Cron triggers: each due time starts an approved script once, never twice.">
    <template #actions>
      <RouterLink to="/schedules/new" :class="writeButtonClass">new schedule</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="loading" label="loading schedules" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <EmptyState v-else-if="schedules.length === 0" title="no schedules" hint="A schedule runs a script on a cron expression in a time zone." />
  <ListFilters v-else :filter="filter">
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="(r: ScheduleView) => `/schedules/${r.slug}`">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-script="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.script ?? "—" }}</span></template>
    <template #cell-cron="{ row }"><span class="font-mono text-xs">{{ row.cron }} · {{ row.timezone }}</span></template>
    <template #cell-state="{ row }">
      <StatusPill v-if="row.broken" label="broken" tone="error" />
      <StatusPill v-else :label="row.enabled ? 'enabled' : 'disabled'" :tone="row.enabled ? 'ok' : 'neutral'" />
    </template>
    <template #cell-next_run_at="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.next_run_at ? formatDateTime(row.next_run_at) : "—" }}</span>
    </template>
    <template #cell-tags="{ row }">
      <TagEditor kind="schedule" :object-key="row.slug" :tags="row.tags" :item="{}" @saved="load(true)" />
    </template>
  </DataTable>
  </ListFilters>
</template>
