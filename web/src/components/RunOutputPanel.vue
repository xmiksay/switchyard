<script setup lang="ts">
// A command run's live output (Fáze 6): the masked lines its runner streamed, polled once a second
// while the run is open, then once more for the tail. Renders nothing for a run without output.
import { onUnmounted, ref, watch } from "vue";
import { runsApi } from "@/api";
import type { RunOutputLine } from "@/api";
import DetailSection from "@/components/DetailSection.vue";

const props = defineProps<{ runId: string; live: boolean }>();
const lines = ref<RunOutputLine[]>([]);
let timer: ReturnType<typeof setInterval> | null = null;

async function fetchMore(): Promise<void> {
  const after = lines.value.length ? lines.value[lines.value.length - 1].seq : 0;
  try {
    const more = await runsApi.output(props.runId, after);
    if (more.length) lines.value = [...lines.value, ...more];
  } catch {
    // Output is a convenience; the run's result is the record.
  }
}

function stop(): void {
  if (timer) clearInterval(timer);
  timer = null;
}

watch(
  () => [props.runId, props.live] as const,
  ([, live], old) => {
    if (!old || old[0] !== props.runId) lines.value = [];
    stop();
    fetchMore();
    if (live) timer = setInterval(fetchMore, 1000);
  },
  { immediate: true },
);
onUnmounted(stop);
</script>

<template>
  <DetailSection v-if="lines.length" title="live output">
    <pre class="max-h-96 overflow-auto bg-surface-raised p-2 font-mono text-xs whitespace-pre-wrap"><span
      v-for="l in lines"
      :key="l.seq"
      :class="l.stream === 'stderr' ? 'text-ink-dim' : 'text-ink'"
    >{{ l.line }}
</span></pre>
  </DetailSection>
</template>
