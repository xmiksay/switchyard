<script setup lang="ts">
// A run's live output (Fáze 6): the masked lines its runner streamed, polled once a second while
// the run is open, then once more for the tail. Renders nothing for a run without output, unless
// `collapsed`: then it is a closed section that reads nothing until opened (an agent run's raw
// `agent` + `stderr` streams under its chat, Fáze 8 — for debugging). Shown in the read-only code
// viewer, one block per run of a stream's lines (an agent's stream-json as JSON, #59).
import { computed, onUnmounted, ref, watch } from "vue";
import { runsApi } from "@/api";
import type { RunOutputLine } from "@/api";
import { readAllPages } from "@/lib/chat";
import { singleFlight } from "@/lib/singleFlight";
import { outputBlocks } from "@/lib/runOutput";
import DetailSection from "@/components/DetailSection.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";

const props = withDefaults(
  defineProps<{ runId: string; live: boolean; streams?: string[]; title?: string; collapsed?: boolean }>(),
  { streams: undefined, title: "live output", collapsed: false },
);
const lines = ref<RunOutputLine[]>([]);
const blocks = computed(() => outputBlocks(lines.value));
const open = ref(!props.collapsed);
let timer: ReturnType<typeof setInterval> | null = null;
const PAGE = 1000;

// Every page (a finished run's output can be longer than one), one read at a time.
const fetchMore = singleFlight(readMore);

async function readMore(): Promise<void> {
  const after = lines.value.length ? lines.value[lines.value.length - 1].seq : 0;
  try {
    const page = (seq: number, limit: number) => runsApi.output(props.runId, seq, props.streams, limit);
    const more = await readAllPages(page, after, PAGE);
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
  () => [props.runId, props.live, open.value] as const,
  ([, live, isOpen], old) => {
    if (!old || old[0] !== props.runId) lines.value = [];
    stop();
    if (!isOpen) return;
    fetchMore();
    if (live) timer = setInterval(fetchMore, 1000);
  },
  { immediate: true },
);
onUnmounted(stop);

function toggled(e: Event): void {
  open.value = (e.target as HTMLDetailsElement).open;
}
</script>

<template>
  <DetailSection v-if="collapsed" :title="title">
    <details @toggle="toggled">
      <summary class="cursor-pointer text-[10px] tracking-wide text-ink-dim uppercase hover:text-read">
        {{ open ? "hide" : "show" }}
      </summary>
      <div v-if="lines.length" class="mt-2 flex max-h-96 flex-col gap-1 overflow-auto">
        <CodeBlock v-for="b in blocks" :key="b.key" :code="b.text" :lang="b.lang" :label="`${b.stream} · ${b.lang}`" :collapse-after-lines="Infinity" />
      </div>
      <p v-else class="mt-2 text-xs text-ink-faint">no output</p>
    </details>
  </DetailSection>
  <DetailSection v-else-if="lines.length" :title="title">
    <div class="flex max-h-96 flex-col gap-1 overflow-auto">
      <CodeBlock v-for="b in blocks" :key="b.key" :code="b.text" :lang="b.lang" :label="`${b.stream} · ${b.lang}`" :collapse-after-lines="Infinity" />
    </div>
  </DetailSection>
</template>
