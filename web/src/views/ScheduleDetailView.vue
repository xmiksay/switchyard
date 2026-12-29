<script setup lang="ts">
// A schedule: its next due time, why it may not fire, its firings (started / skipped / missed /
// refused / manual) and "run now" (a manual firing, under the same overlap rule).
import TagEditor from "@/components/tags/TagEditor.vue";
import { computed, onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { errorMessages, errorMessage, schedulesApi } from "@/api";
import type { FiringView, ScheduleView } from "@/api";
import { useSessionStore } from "@/stores/session";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import DataTable from "@/components/DataTable.vue";
import StatusPill from "@/components/StatusPill.vue";
import RunStateCell from "@/components/triggers/RunStateCell.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import type { Column } from "@/lib/table";
import { formatDateTime } from "@/lib/format";
import { canManageTrigger, firingTone } from "@/lib/triggers";
import { dangerButtonClass, primaryButtonClass, writeButtonClass } from "@/lib/formStyle";

const props = defineProps<{ slug: string }>();
const router = useRouter();
const session = useSessionStore();
const schedule = ref<ScheduleView | null>(null);
const firings = ref<FiringView[] | null>(null);
const error = ref<string | null>(null);
const actionErrors = ref<string[]>([]);

const manage = computed(() => (schedule.value ? canManageTrigger(session.me) : false));

async function load(): Promise<void> {
  error.value = null;
  try {
    schedule.value = await schedulesApi.get(props.slug);
  } catch (e) {
    error.value = errorMessage(e);
    return;
  }
  firings.value = await schedulesApi.firings(props.slug).catch(() => null);
}
onMounted(load);

async function runNow(): Promise<void> {
  actionErrors.value = [];
  try {
    const { run_id } = await schedulesApi.runNow(props.slug);
    router.push(`/runs/${run_id}`);
  } catch (e) {
    actionErrors.value = errorMessages(e);
    await load();
  }
}

async function remove(): Promise<void> {
  try {
    await schedulesApi.remove(props.slug);
    router.push("/schedules");
  } catch (e) {
    actionErrors.value = errorMessages(e);
  }
}

const columns: Column[] = [
  { key: "scheduled_for", label: "due" },
  { key: "fired_at", label: "fired" },
  { key: "status", label: "status" },
  { key: "run", label: "run" },
];
</script>

<template>
  <ErrorState v-if="error" :message="error" @retry="load" />
  <LoadingState v-else-if="!schedule" label="loading schedule" />
  <div v-else class="flex flex-col gap-6">
    <PageHeader :title="schedule.slug" :subtitle="schedule.description ?? 'schedule'" :back="{ to: '/schedules', label: 'schedules' }">
      <template v-if="manage" #actions>
        <button type="button" :class="writeButtonClass" @click="runNow">run now</button>
        <RouterLink :to="`/schedules/${schedule.slug}/edit`" :class="primaryButtonClass">edit</RouterLink>
        <button type="button" :class="dangerButtonClass" @click="remove">delete</button>
      </template>
    </PageHeader>
    <ValidationErrors :errors="actionErrors" />
    <DetailSection title="schedule">
      <dl>
        <FieldRow label="tags"><TagEditor kind="schedule" :object-key="schedule.slug" :tags="schedule.tags" :item="{}" @saved="load" /></FieldRow>
        <FieldRow label="state">
          <StatusPill v-if="schedule.broken" label="broken" tone="error" />
          <StatusPill v-else :label="schedule.enabled ? 'enabled' : 'disabled'" :tone="schedule.enabled ? 'ok' : 'neutral'" />
        </FieldRow>
        <FieldRow v-if="schedule.problems.length" label="problems">
          <ul class="text-xs text-error"><li v-for="p in schedule.problems" :key="p">{{ p }}</li></ul>
        </FieldRow>
        <FieldRow label="cron" mono>{{ schedule.cron }} · {{ schedule.timezone }}</FieldRow>
        <FieldRow label="next due">{{ schedule.next_run_at ? formatDateTime(schedule.next_run_at) : "—" }}</FieldRow>
        <FieldRow label="script">
          <RouterLink v-if="schedule.script" :to="`/scripts/${schedule.script}`" class="text-read hover:underline">{{ schedule.script }}</RouterLink>
          <span v-else class="text-ink-faint">none</span>
        </FieldRow>
        <FieldRow label="arguments"><DataViewer :value="schedule.args" /></FieldRow>
      </dl>
    </DetailSection>
    <DetailSection v-if="firings" title="firings">
      <p v-if="firings.length === 0" class="text-xs text-ink-faint">no firings yet</p>
      <DataTable
        v-else
        :columns="columns"
        :rows="firings"
        :row-key="(r) => r.id"
        :row-to="(r) => (r.run_id && r.run_status ? `/runs/${r.run_id}` : null)"
        :row-label="(r) => `open run ${r.run_id}`"
      >
        <template #cell-scheduled_for="{ row }"><span class="font-mono text-xs">{{ formatDateTime(row.scheduled_for) }}</span></template>
        <template #cell-fired_at="{ row }"><span class="font-mono text-xs">{{ formatDateTime(row.fired_at) }}</span></template>
        <template #cell-status="{ row }">
          <StatusPill :label="row.status" :tone="firingTone(row.status)" />
          <span v-if="row.error" class="ml-1.5 text-[11px] text-ink-faint">{{ row.error }}</span>
        </template>
        <template #cell-run="{ row }"><RunStateCell :row="row" /></template>
      </DataTable>
    </DetailSection>
  </div>
</template>
