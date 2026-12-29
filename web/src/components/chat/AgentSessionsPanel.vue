<script setup lang="ts">
// A session agent's sessions (Fáze 8): the newest first (for whoever reads its runs) and a new
// one from a prompt and vars.
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { ApiError, agentSessionsApi } from "@/api";
import type { SessionSummary } from "@/api";
import StatusPill from "@/components/StatusPill.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { parseJsonField } from "@/lib/structured";
import { formatCost } from "@/lib/format";
import { fieldClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import { useLatestLoad } from "@/composables/useLatestLoad";
import { useRefreshOnReturn } from "@/composables/useRefreshOnReturn";

const props = defineProps<{ slug: string }>();
const router = useRouter();
const sessions = ref<SessionSummary[] | null>(null);
const prompt = ref("");
const varsText = ref("{}");
const errors = ref<string[]>([]);
const starting = ref(false);

// Sessions are started elsewhere too (over MCP `agent.test`, by scripts): re-read on return. A
// failed read leaves `null` — the list is only for readers of this agent's runs.
const { load } = useLatestLoad(
  () => agentSessionsApi.list(props.slug),
  (v) => (sessions.value = v),
  { onError: () => (sessions.value = null) },
);
onMounted(() => load());
useRefreshOnReturn(() => load(true));

async function start(): Promise<void> {
  errors.value = [];
  const vars = parseJsonField<Record<string, unknown>>("vars", varsText.value.trim() || "{}", "object");
  if ("error" in vars) {
    errors.value = [vars.error];
    return;
  }
  starting.value = true;
  try {
    const s = await agentSessionsApi.start(props.slug, { prompt: prompt.value || undefined, vars: vars.value });
    router.push(`/agents/${props.slug}/sessions/${s.session_id}`);
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : [e instanceof Error ? e.message : "request failed"];
  } finally {
    starting.value = false;
  }
}
</script>

<template>
  <div class="flex flex-col gap-3">
    <ValidationErrors :errors="errors" />
    <textarea v-model="prompt" rows="2" placeholder="first message (data, given as <input>)" :class="textareaClass" />
    <div class="flex gap-3">
      <input v-model="varsText" placeholder="vars (YAML or JSON)" class="flex-1 font-mono" :class="fieldClass" />
      <button type="button" :class="primaryButtonClass" :disabled="starting" @click="start">
        {{ starting ? "starting…" : "new session" }}
      </button>
    </div>
    <p v-if="sessions === null" class="text-xs text-ink-faint">sessions are shown to readers of this agent's runs</p>
    <ul v-else class="flex flex-col gap-1 text-xs">
      <li v-if="!sessions.length" class="text-ink-faint">no sessions yet</li>
      <li v-for="s in sessions" :key="s.id" class="flex items-center gap-3">
        <RouterLink :to="`/agents/${slug}/sessions/${s.id}`" class="font-mono text-read hover:underline">{{ s.id.slice(0, 8) }}</RouterLink>
        <StatusPill :label="s.phase === 'ended' ? `ended: ${s.ended_by ?? '—'}` : s.phase" :tone="s.phase === 'ended' ? 'neutral' : 'read'" />
        <span>turn {{ s.turns }}</span>
        <span>{{ formatCost(s.cost_usd) }}</span>
        <span class="text-ink-faint">{{ new Date(s.created_at).toLocaleString() }}</span>
      </li>
    </ul>
  </div>
</template>
