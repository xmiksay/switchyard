<script setup lang="ts">
// An agent run's chat on its run page (Fáze 8): its `chat` and `input` lines as the flat chat,
// read-only, polled once a second while the run is open. The raw stream-json stays in `agent`.
import { onUnmounted, ref, watch } from "vue";
import { runsApi } from "@/api";
import type { ChatItem } from "@/api";
import { parseChatLines, readAllPages } from "@/lib/chat";
import DetailSection from "@/components/DetailSection.vue";
import ChatTranscript from "./ChatTranscript.vue";

const props = defineProps<{ runId: string; live: boolean }>();
const items = ref<ChatItem[]>([]);
let seq = 0;
let timer: ReturnType<typeof setInterval> | null = null;
const PAGE = 1000;

// Every page, one read at a time (see `RunOutputPanel`).
let inFlight: Promise<void> | null = null;
function fetchMore(): Promise<void> {
  inFlight ??= readMore().finally(() => (inFlight = null));
  return inFlight;
}

async function readMore(): Promise<void> {
  try {
    const page = (after: number, limit: number) => runsApi.output(props.runId, after, ["chat", "input"], limit);
    const more = await readAllPages(page, seq, PAGE);
    if (more.length) {
      seq = more[more.length - 1].seq;
      items.value = [...items.value, ...parseChatLines(more.map((l) => l.line))];
    }
  } catch {
    // The chat is a view; the run's result is the record.
  }
}

function stop(): void {
  if (timer) clearInterval(timer);
  timer = null;
}

watch(
  () => [props.runId, props.live] as const,
  ([, live], old) => {
    if (!old || old[0] !== props.runId) {
      items.value = [];
      seq = 0;
    }
    stop();
    fetchMore();
    if (live) timer = setInterval(fetchMore, 1000);
  },
  { immediate: true },
);
onUnmounted(stop);
</script>

<template>
  <DetailSection v-if="items.length" title="chat">
    <ChatTranscript :items="items" />
  </DetailSection>
</template>
