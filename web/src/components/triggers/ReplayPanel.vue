<script setup lang="ts">
// "Replay" (roadmap Fáze 3, S7): a test run of the hook's script with a delivery as event() —
// against its draft when one is pending (its author only), else the approved script. A stored
// delivery is offered only to whoever may read it; anyone may paste a payload. The delivery
// itself never changes.
import { ref } from "vue";
import { ApiError, hooksApi } from "@/api";
import type { DeliveryView, ScriptTestResult } from "@/api";
import { runTone } from "@/lib/tone";
import { fieldClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import JsonViewer from "@/components/JsonViewer.vue";
import StatusPill from "@/components/StatusPill.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ScriptCallBreakdown from "@/components/ScriptCallBreakdown.vue";

const props = defineProps<{ hook: string; deliveries: DeliveryView[] }>();

const source = ref<string>(props.deliveries[0]?.id ?? "paste");
const headers = ref('{\n  "x-github-event": "push"\n}');
const body = ref("{}");
const running = ref(false);
const errors = ref<string[]>([]);
const result = ref<ScriptTestResult | null>(null);

function parse(text: string, what: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    throw new ApiError(400, [`${what} is not valid JSON`]);
  }
}

async function replay(): Promise<void> {
  running.value = true;
  errors.value = [];
  try {
    const request =
      source.value === "paste"
        ? {
            payload: {
              headers: parse(headers.value, "headers") as Record<string, string>,
              body: parse(body.value, "body"),
            },
          }
        : { delivery: source.value };
    result.value = await hooksApi.replay(props.hook, { ...request, include_raw: true });
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    running.value = false;
  }
}
</script>

<template>
  <div class="flex flex-col gap-3">
    <select v-model="source" :class="fieldClass + ' max-w-96'">
      <option value="paste">a pasted payload</option>
      <option v-for="d in deliveries" :key="d.id" :value="d.id">delivery {{ d.delivery_id }} ({{ d.status }})</option>
    </select>
    <template v-if="source === 'paste'">
      <label class="text-[11px] tracking-[0.1em] text-ink-faint uppercase">headers (JSON object; only kept headers reach the script)</label>
      <textarea v-model="headers" rows="3" :class="textareaClass + ' font-mono'" />
      <label class="text-[11px] tracking-[0.1em] text-ink-faint uppercase">body (JSON)</label>
      <textarea v-model="body" rows="5" :class="textareaClass + ' font-mono'" />
    </template>
    <ValidationErrors :errors="errors" />
    <button type="button" :class="primaryButtonClass + ' self-start'" :disabled="running" @click="replay">
      {{ running ? "running…" : "replay" }}
    </button>
    <div v-if="result" class="flex flex-col gap-3 border-t border-border pt-3">
      <div class="flex items-center gap-3">
        <StatusPill :label="result.status" :tone="runTone(result.status, result.outcome)" />
        <RouterLink :to="`/runs/${result.run_id}`" class="text-xs text-read hover:underline">view run</RouterLink>
      </div>
      <JsonViewer v-if="result.failure" :value="result.failure" />
      <JsonViewer v-else :value="result.value" />
      <ScriptCallBreakdown :calls="result.calls" />
    </div>
  </div>
</template>
