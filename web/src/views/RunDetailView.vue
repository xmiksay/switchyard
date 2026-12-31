<script setup lang="ts">
// A single run's audit record — the full row `GET /api/runs/{id}` returns, not a trimmed view of
// it. This is where the product's "auditability" claim becomes something a person can look at.
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useRunsStore } from "@/stores/runs";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import RunCallTimeline from "@/components/RunCallTimeline.vue";
import RunBudgetUsage from "@/components/RunBudgetUsage.vue";
import RunErrorList from "@/components/RunErrorList.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import ExecView from "@/components/code/ExecView.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import RunChildren from "@/components/RunChildren.vue";
import RunOutputPanel from "@/components/RunOutputPanel.vue";
import RunChatPanel from "@/components/chat/RunChatPanel.vue";
import RunInputsPanel from "@/components/runs/RunInputsPanel.vue";
import { runIsLive, runTone } from "@/lib/tone";
import { formatBytes, formatDateTime, formatMillis } from "@/lib/format";
import { runnerLine } from "@/lib/runExec";
import { runErrorList } from "@/lib/runErrors";

const props = defineProps<{ id: string }>();
const store = useRunsStore();

function load(): void {
  store.fetchOne(props.id);
}
onMounted(load);
watch(() => props.id, load);

const run = computed(() => store.detail);
const live = computed(() => (run.value ? runIsLive(run.value.status) : false));
const errors = computed(() => runErrorList(run.value?.errors));

// A live run is polled until it ends; the server keeps running it whatever this page does.
const POLL_MS = 2000;
let timer: ReturnType<typeof setInterval> | null = null;
watch(
  live,
  (isLive) => {
    if (isLive && timer === null) {
      timer = setInterval(() => store.refreshOne(props.id), POLL_MS);
    } else if (!isLive && timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  },
  { immediate: true },
);
onUnmounted(() => {
  if (timer !== null) clearInterval(timer);
});

const stopping = ref(false);
async function stop(): Promise<void> {
  stopping.value = true;
  await store.cancel(props.id);
  stopping.value = false;
}

const triggerPath = computed(() => {
  const r = run.value;
  if (!r) return null;
  if (r.caller_kind === "hook") return `/hooks/${r.caller_id}`;
  if (r.caller_kind === "schedule") return `/schedules/${r.caller_id}`;
  return null;
});

const targetPath = computed(() => {
  const r = run.value;
  if (!r) return "#";
  if (r.target_kind === "endpoint") return `/endpoints/${r.target_slug}`;
  if (r.target_kind === "command") return `/commands/${r.target_slug}`;
  if (r.target_kind === "agent") return `/agents/${r.target_slug}`;
  return r.target_kind === "api_call" ? `/api-calls/${r.target_slug}` : `/scripts/${r.target_slug}`;
});

// The definition snapshot is the thing you go looking for occasionally and never want in your
// way the rest of the time (see this view's brief) — collapsed until asked for, every time.
const showSnapshot = ref(false);

// An agent run shows its chat; the stream-json and stderr behind it stay one click away.
const RAW_STREAMS = ["agent", "stderr"];
</script>

<template>
  <LoadingState v-if="store.detailLoading" label="loading run" />
  <ErrorState v-else-if="store.detailError" :message="store.detailError" @retry="load" />
  <div v-else-if="run">
    <PageHeader :title="run.tool_name" subtitle="run" :back="{ to: '/runs', label: 'runs' }">
      <template #actions>
        <StatusPill :label="run.status" :tone="runTone(run.status, run.outcome)" />
        <button
          v-if="live"
          type="button"
          class="border border-error/60 px-2 py-1 text-[10px] tracking-wide text-error uppercase disabled:opacity-40"
          :disabled="stopping || run.cancel_requested_at !== null"
          @click="stop"
        >
          {{ run.cancel_requested_at ? "stopping…" : "stop" }}
        </button>
        <span v-if="store.cancelError" class="text-xs text-error">{{ store.cancelError }}</span>
      </template>
    </PageHeader>

    <DetailSection title="summary">
      <dl>
        <FieldRow label="id" mono>{{ run.id }}</FieldRow>
        <FieldRow label="when">{{ formatDateTime(run.created_at) }}</FieldRow>
        <FieldRow label="outcome">{{ run.outcome ?? "—" }}</FieldRow>
        <FieldRow label="finished">{{ run.finished_at ? formatDateTime(run.finished_at) : "—" }}</FieldRow>
        <FieldRow label="deadline">{{ formatDateTime(run.deadline_at) }}</FieldRow>
        <FieldRow label="channel">{{ run.channel }}</FieldRow>
        <FieldRow v-if="run.parent_run_id" label="parent run">
          <RouterLink :to="`/runs/${run.parent_run_id}`" class="font-mono text-xs text-read hover:underline">
            {{ run.parent_run_id }}
          </RouterLink>
        </FieldRow>
        <FieldRow label="execution start">
          {{ formatDateTime(run.execution_start) }}
          <span class="ml-2 text-[11px] text-ink-faint">
            the frozen clock a script's execution_start() reads — replayable from this value only
            if the script never called now() instead
          </span>
        </FieldRow>
        <FieldRow v-if="run.endpoint_slug" label="endpoint">
          <RouterLink :to="`/endpoints/${run.endpoint_slug}`" class="text-read hover:underline">
            {{ run.endpoint_slug }}
          </RouterLink>
        </FieldRow>
        <FieldRow v-if="triggerPath" label="trigger">
          <RouterLink :to="triggerPath" class="text-read hover:underline">{{ run.caller_kind }} {{ run.caller_id }}</RouterLink>
          <span v-if="run.trigger_event_id" class="ml-2 font-mono text-[11px] text-ink-faint">event {{ run.trigger_event_id }}</span>
          <span v-if="run.first_write_at" class="ml-2 text-[11px] text-ink-faint">
            first write {{ formatDateTime(run.first_write_at) }} — not retried past it
          </span>
        </FieldRow>
        <FieldRow label="target">
          <RouterLink :to="targetPath" class="text-read hover:underline">{{ run.target_slug }}</RouterLink>
          <span class="ml-2 text-xs text-ink-faint">({{ run.target_kind }})</span>
        </FieldRow>
        <FieldRow label="caller">
          <span class="mr-2 text-[11px] tracking-wide text-ink-faint uppercase">{{ run.caller_kind }}</span>
          <span class="font-mono text-xs text-ink">{{ run.caller_id }}</span>
        </FieldRow>
        <FieldRow label="request id" mono>{{ run.request_id }}</FieldRow>
        <FieldRow label="calls made">{{ run.calls_made }}</FieldRow>
        <FieldRow label="bytes in">{{ formatBytes(run.bytes_in) }}</FieldRow>
        <FieldRow label="pages fetched">{{ run.pages_fetched }}</FieldRow>
        <FieldRow v-if="run.timings" label="elapsed">{{ formatMillis(run.timings.elapsed_ms) }}</FieldRow>
      </dl>
    </DetailSection>

    <RunInputsPanel
      :inputs="run.inputs"
      :input="run.input_redacted"
      :status="run.status"
      :snapshot="run.definition_snapshot"
    />

    <DetailSection v-if="run.children.length > 0" title="child runs">
      <RunChildren :runs="run.children" />
    </DetailSection>

    <DetailSection title="budget usage">
      <RunBudgetUsage :snapshot="run.budget_snapshot" :timings="run.timings" />
    </DetailSection>

    <DetailSection v-if="errors.length > 0" title="errors">
      <RunErrorList :errors="errors" />
    </DetailSection>

    <DetailSection title="definition">
      <dl class="mb-3">
        <FieldRow label="digest" mono>{{ run.definition_digest }}</FieldRow>
      </dl>
      <p class="mb-2 text-xs text-ink-dim">
        The compiled api_call/script/service/budgets slice this run actually executed against.
        Definitions are mutable and last-write-wins, so this snapshot — not the current
        definition — is the only record of what the tool looked like at this moment.
      </p>
      <button
        type="button"
        class="mb-2 border border-border-strong px-2 py-1 text-[10px] tracking-wide text-ink-dim uppercase hover:text-read"
        @click="showSnapshot = !showSnapshot"
      >
        {{ showSnapshot ? "hide" : "show" }} definition snapshot
      </button>
      <DataViewer v-if="showSnapshot" :value="run.definition_snapshot" />
    </DetailSection>

    <template v-if="run.target_kind === 'agent'">
      <RunChatPanel :run-id="run.id" :live="live" />
      <RunOutputPanel :run-id="run.id" :live="live" :streams="RAW_STREAMS" title="Surový výstup" collapsed />
    </template>
    <RunOutputPanel v-else :run-id="run.id" :live="live" />

    <DetailSection v-if="run.exec" title="process">
      <p class="mb-2 text-xs text-ink-faint">
        What the command's process did on its runner. Its output (masked, cut) is the result below.
      </p>
      <p v-if="runnerLine(run.exec)" class="mb-2 font-mono text-xs">runner: {{ runnerLine(run.exec) }}</p>
      <ExecView :exec="run.exec" />
    </DetailSection>

    <DetailSection title="input">
      <DataViewer :value="run.input_redacted" null-label="no input recorded" />
    </DetailSection>

    <DetailSection title="result">
      <p class="mb-3 text-xs text-ink-faint">
        Calls are listed by input index (seq), not completion order — this is not a timing trace.
      </p>
      <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
        <div>
          <div class="mb-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase">upstream calls</div>
          <RunCallTimeline :calls="run.calls" />
        </div>
        <div>
          <div class="mb-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase">projected output</div>
          <DataViewer :value="run.output_redacted" null-label="no output recorded" />
        </div>
      </div>
    </DetailSection>
  </div>
</template>
