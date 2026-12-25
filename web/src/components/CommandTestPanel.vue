<script setup lang="ts">
// A command's preview (the script and the environment the arguments render to; runs nothing —
// every reader's) and test run (a real process on a runner: an approved space command for
// approver/admin, a draft only for its approver/admin author, a personal one for its owner).
import { computed, ref } from "vue";
import { ApiError, commandsApi } from "@/api";
import type { CommandPreview, CommandTestResult, CommandView } from "@/api";
import { asPackParams } from "@/lib/commandScript";
import { runTone } from "@/lib/tone";
import ArgsForm from "@/components/form/ArgsForm.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import StatusPill from "@/components/StatusPill.vue";
import JsonViewer from "@/components/JsonViewer.vue";
import { ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";

const props = defineProps<{ command: CommandView }>();
const argsForm = ref<InstanceType<typeof ArgsForm> | null>(null);
const params = computed(() => asPackParams(props.command.params));
const preview = ref<CommandPreview | null>(null);
const result = ref<CommandTestResult | null>(null);
const errors = ref<string[]>([]);
const running = ref(false);

function args(): Record<string, unknown> {
  return argsForm.value?.args ?? {};
}

async function showPreview(): Promise<void> {
  errors.value = [];
  try {
    preview.value = await commandsApi.preview(props.command.slug, args());
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  }
}

async function run(): Promise<void> {
  errors.value = [];
  running.value = true;
  try {
    result.value = await commandsApi.test(props.command.slug, args());
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    running.value = false;
  }
}
</script>

<template>
  <div class="flex flex-col gap-4">
    <ArgsForm ref="argsForm" :params="params" />
    <div class="flex items-center gap-3">
      <button type="button" :class="ghostButtonClass" @click="showPreview">preview</button>
      <button type="button" :class="primaryButtonClass" :disabled="running" @click="run">
        {{ running ? "running…" : "run on a runner" }}
      </button>
    </div>
    <ValidationErrors :errors="errors" />
    <div v-if="preview" class="border border-border p-3">
      <div class="mb-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase">
        script and environment (nothing ran)
      </div>
      <template v-if="preview.ok">
        <pre class="font-mono text-xs whitespace-pre-wrap text-ink"><template v-for="(line, i) in preview.script" :key="i">$ {{ line }}
</template></pre>
        <ul class="mt-2 flex flex-col gap-0.5 font-mono text-xs text-ink-dim">
          <li v-for="(v, k) in preview.env" :key="k">{{ k }}={{ JSON.stringify(v) }}</li>
        </ul>
        <p class="mt-1 text-xs text-ink-faint">
          runner labels: {{ preview.runner.labels.join(", ") || "any runner of its scope" }}
        </p>
      </template>
      <p v-else class="text-xs text-error">{{ preview.error }}</p>
    </div>
    <div v-if="result" class="flex flex-col gap-2 border border-border p-3">
      <div class="flex items-center gap-3">
        <StatusPill :label="result.outcome ?? result.status" :tone="runTone(result.status, result.outcome)" />
        <span v-if="result.draft" class="text-xs text-write">draft</span>
        <RouterLink :to="`/runs/${result.run_id}`" class="text-xs text-read hover:underline">run</RouterLink>
        <span v-if="result.exec" class="font-mono text-xs text-ink-dim">
          exit {{ result.exec.exit_code ?? "—" }} · signal {{ result.exec.signal ?? "—" }} · {{ result.exec.duration_ms ?? "—" }} ms
        </span>
      </div>
      <p v-if="result.error" class="text-xs text-error">{{ result.error }}</p>
      <div class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">result ($SY_RESULT)</div>
      <JsonViewer :value="result.value ?? null" />
      <template v-if="result.exec">
        <div class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">
          stdout<span v-if="result.exec.truncated?.stdout"> · truncated</span>
        </div>
        <pre class="max-h-64 overflow-auto bg-surface-raised p-2 font-mono text-xs whitespace-pre-wrap">{{ result.exec.stdout }}</pre>
        <div class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">
          stderr<span v-if="result.exec.truncated?.stderr"> · truncated</span>
        </div>
        <pre class="max-h-64 overflow-auto bg-surface-raised p-2 font-mono text-xs whitespace-pre-wrap">{{ result.exec.stderr }}</pre>
      </template>
      <JsonViewer v-if="result.exec" :value="result.exec" />
    </div>
  </div>
</template>
