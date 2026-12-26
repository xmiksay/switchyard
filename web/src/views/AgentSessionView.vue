<script setup lang="ts">
// One session of a session agent (Fáze 8): its header (state, turn, idle and max time, cost,
// Stop), the flat chat of all its runs, and the message box. While it is not ended, the session
// and its current run's transcript are polled once a second.
import { computed, onUnmounted, ref, watch } from "vue";
import { ApiError, agentSessionsApi, runsApi } from "@/api";
import type { ChatItem, SessionView } from "@/api";
import { parseChatLines, readAllPages } from "@/lib/chat";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ChatTranscript from "@/components/chat/ChatTranscript.vue";
import ChatComposer from "@/components/chat/ChatComposer.vue";
import SessionHeader from "@/components/chat/SessionHeader.vue";

const props = defineProps<{ slug: string; id: string }>();
const STREAMS = ["chat", "input"];
const PAGE = 1000;
const session = ref<SessionView | null>(null);
const loadError = ref<string | null>(null);
const errors = ref<string[]>([]);
/** Per run: its transcript lines so far and the last seq read. */
const lines = ref<Record<string, { seq: number; items: ChatItem[] }>>({});
const now = ref(Date.now());
const sending = ref(false);
const stopping = ref(false);
const composer = ref<InstanceType<typeof ChatComposer> | null>(null);
let timer: ReturnType<typeof setInterval> | null = null;

const items = computed(() => (session.value?.runs ?? []).flatMap((r) => lines.value[r]?.items ?? []));

async function readRun(run: string): Promise<void> {
  const known = lines.value[run] ?? { seq: 0, items: [] };
  // A long run spans several pages; read them all, not just the first.
  const more = await readAllPages((after, limit) => runsApi.output(run, after, STREAMS, limit), known.seq, PAGE);
  if (!more.length && lines.value[run]) return;
  lines.value = {
    ...lines.value,
    [run]: {
      seq: more.length ? more[more.length - 1].seq : known.seq,
      items: [...known.items, ...parseChatLines(more.map((l) => l.line))],
    },
  };
}

async function refresh(): Promise<void> {
  now.value = Date.now();
  try {
    const s = await agentSessionsApi.get(props.slug, props.id);
    const fresh = !session.value;
    const ended = session.value?.phase === "ended";
    session.value = s;
    loadError.value = null;
    // Every run once, the current one while it may still write.
    for (const run of s.runs) {
      if (fresh || !lines.value[run] || run === s.current_run_id) await readRun(run);
    }
    if (s.phase === "ended" && ended) stopPolling();
  } catch (e) {
    loadError.value = e instanceof Error ? e.message : "request failed";
  }
}

function stopPolling(): void {
  if (timer) clearInterval(timer);
  timer = null;
}

function startPolling(): void {
  if (!timer) timer = setInterval(refresh, 1000);
}

watch(
  () => [props.slug, props.id],
  () => {
    session.value = null;
    lines.value = {};
    refresh();
    startPolling();
  },
  { immediate: true },
);
onUnmounted(stopPolling);

async function send(text: string): Promise<void> {
  errors.value = [];
  sending.value = true;
  try {
    await agentSessionsApi.send(props.slug, props.id, text);
    composer.value?.clear();
    startPolling();
    await refresh();
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    sending.value = false;
  }
}

async function stop(): Promise<void> {
  stopping.value = true;
  try {
    await agentSessionsApi.stop(props.slug, props.id);
    await refresh();
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    stopping.value = false;
  }
}
</script>

<template>
  <ErrorState v-if="loadError && !session" :message="loadError" @retry="refresh" />
  <LoadingState v-else-if="!session" label="loading session" />
  <div v-else class="flex flex-col gap-4">
    <PageHeader :title="`session ${session.session_id.slice(0, 8)}`" :subtitle="`agent ${session.agent}`" :back="{ to: `/agents/${slug}`, label: slug }" />
    <SessionHeader :session="session" :now="now" :stopping="stopping" @stop="stop" />
    <ValidationErrors :errors="errors" />
    <DetailSection title="chat">
      <ChatTranscript :items="items" />
    </DetailSection>
    <DetailSection title="message">
      <ChatComposer ref="composer" :session="session" :sending="sending" @send="send" />
    </DetailSection>
    <DetailSection title="runs">
      <ul class="flex flex-col gap-1 font-mono text-xs">
        <li v-for="r in session.runs" :key="r">
          <RouterLink :to="`/runs/${r}`" class="text-read hover:underline">{{ r }}</RouterLink>
        </li>
      </ul>
    </DetailSection>
  </div>
</template>
