<script setup lang="ts">
// A session's state (Fáze 8): its status, how long it runs, its turn, the idle time and the
// run's time left, what it cost, and Stop.
import { computed } from "vue";
import type { SessionView } from "@/api";
import StatusPill from "@/components/StatusPill.vue";
import { formatCost } from "@/lib/agents";
import { formatSpan, msUntil } from "@/lib/chat";
import { ghostButtonClass } from "@/lib/formStyle";
import type { Tone } from "@/lib/tone";

const props = defineProps<{ session: SessionView; now: number; stopping: boolean }>();
defineEmits<{ stop: [] }>();
const s = computed(() => props.session);
const ended = computed(() => s.value.phase === "ended");
const tone = computed<Tone>(() => {
  if (s.value.status === "waiting_input") return "read";
  if (!ended.value) return "neutral";
  return s.value.ended_by === "idle" || s.value.ended_by === "exited" ? "ok" : "denied";
});
const runStart = computed(() => (s.value.current_run ? Date.parse(s.value.current_run.started_at) : null));
const elapsed = computed(() => (runStart.value === null || ended.value ? null : props.now - runStart.value));
const maxLeft = computed(() =>
  runStart.value === null || ended.value || s.value.max_duration_ms === null
    ? null
    : Math.max(0, runStart.value + s.value.max_duration_ms - props.now),
);
const idleLeft = computed(() => (s.value.status === "waiting_input" ? msUntil(s.value.idle_deadline_at, props.now) : null));
</script>

<template>
  <div class="flex flex-wrap items-center gap-4 border border-border p-3 text-xs">
    <StatusPill :label="ended ? `ended: ${s.ended_by ?? '—'}` : s.status" :tone="tone" />
    <span>turn {{ s.turns }}</span>
    <span>cost {{ formatCost(s.cost_usd) }}</span>
    <span v-if="elapsed !== null">running {{ formatSpan(elapsed) }}</span>
    <span v-if="idleLeft !== null">idle ends in {{ formatSpan(idleLeft) }}</span>
    <span v-if="maxLeft !== null">max time left {{ formatSpan(maxLeft) }}</span>
    <span v-if="ended && s.resumable_until" class="text-ink-dim">a message continues it until {{ new Date(s.resumable_until).toLocaleString() }}</span>
    <span v-if="s.draft" class="text-write">draft</span>
    <button v-if="!ended && s.can_write" type="button" :class="ghostButtonClass" :disabled="stopping" @click="$emit('stop')">
      {{ stopping ? "stopping…" : "stop" }}
    </button>
  </div>
</template>
