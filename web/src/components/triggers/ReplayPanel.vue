<script setup lang="ts">
// "Replay" (roadmap Fáze 3, S7): a test run of the hook's script with a delivery as event() —
// against its draft when one is pending (its author only), else the approved script. A stored
// delivery is offered only to whoever may read it; anyone may paste a payload. The delivery
// itself never changes.
import { ref } from "vue";
import { errorMessages, ApiError, hooksApi } from "@/api";
import type { DeliveryView, ScriptTestResult } from "@/api";
import { runTone } from "@/lib/tone";
import { fieldClass, primaryButtonClass } from "@/lib/formStyle";
import { parseStructured } from "@/lib/structured";
import { replayHeaders } from "@/lib/replayHeaders";
import CodeEditor from "@/components/code/CodeEditor.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import StatusPill from "@/components/StatusPill.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ScriptCallBreakdown from "@/components/ScriptCallBreakdown.vue";

const props = defineProps<{ hook: string; deliveries: DeliveryView[] }>();

const source = ref<string>(props.deliveries[0]?.id ?? "paste");
const headers = ref("x-github-event: push\n");
const body = ref("{}");
const running = ref(false);
const errors = ref<string[]>([]);
const result = ref<ScriptTestResult | null>(null);

function parseBody(text: string): unknown {
  const r = parseStructured(text);
  if ("error" in r) throw new ApiError(400, [`body is not valid YAML or JSON: ${r.error.message}`]);
  return r.value;
}

function parseHeaders(text: string): Record<string, string> {
  const r = replayHeaders(text);
  if ("error" in r) throw new ApiError(400, [r.error]);
  return r.value;
}

async function replay(): Promise<void> {
  running.value = true;
  errors.value = [];
  try {
    const request =
      source.value === "paste"
        ? {
            payload: {
              headers: parseHeaders(headers.value),
              body: parseBody(body.value),
            },
          }
        : { delivery: source.value };
    result.value = await hooksApi.replay(props.hook, { ...request, include_raw: true });
  } catch (e) {
    errors.value = errorMessages(e);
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
      <label class="text-[11px] tracking-[0.1em] text-ink-faint uppercase">headers (an object, YAML or JSON; only kept headers reach the script)</label>
      <CodeEditor v-model="headers" lang="structured" :rows="3" label="headers" />
      <label class="text-[11px] tracking-[0.1em] text-ink-faint uppercase">body (YAML or JSON)</label>
      <CodeEditor v-model="body" lang="structured" :rows="5" label="body" />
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
      <DataViewer v-if="result.failure" :value="result.failure" />
      <DataViewer v-else :value="result.value" />
      <ScriptCallBreakdown :calls="result.calls" />
    </div>
  </div>
</template>
