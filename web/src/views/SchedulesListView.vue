<script setup lang="ts">
// Schedules (roadmap Fáze 3): cron triggers starting an approved script. No catch-up after an
// outage; an overlapping firing is skipped.
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { ApiError, schedulesApi } from "@/api";
import type { ScheduleView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import StatusPill from "@/components/StatusPill.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import { formatDateTime } from "@/lib/format";
import { writeButtonClass } from "@/lib/formStyle";

const router = useRouter();
const schedules = ref<ScheduleView[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    schedules.value = await schedulesApi.list();
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : "request failed";
  } finally {
    loading.value = false;
  }
}
onMounted(load);

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "script", label: "script" },
  { key: "cron", label: "cron" },
  { key: "state", label: "state" },
  { key: "next_run_at", label: "next" },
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
  <DataTable v-else :columns="columns" :rows="schedules" :row-key="(r) => r.slug" @row-click="(r: ScheduleView) => router.push(`/schedules/${r.slug}`)">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-scope="{ row }"><ScopeBadge :item="row" /></template>
    <template #cell-script="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.script ?? "—" }}</span></template>
    <template #cell-cron="{ row }"><span class="font-mono text-xs">{{ row.cron }} · {{ row.timezone }}</span></template>
    <template #cell-state="{ row }">
      <StatusPill v-if="row.broken" label="broken" tone="error" />
      <StatusPill v-else :label="row.enabled ? 'enabled' : 'disabled'" :tone="row.enabled ? 'ok' : 'neutral'" />
    </template>
    <template #cell-next_run_at="{ row }">
      <span class="font-mono text-xs text-ink-dim">{{ row.next_run_at ? formatDateTime(row.next_run_at) : "—" }}</span>
    </template>
  </DataTable>
</template>
