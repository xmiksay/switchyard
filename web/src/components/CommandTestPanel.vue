<script setup lang="ts">
// A command's argv preview (runs nothing — every reader's) and test run (a real process on the
// server: an approved command for approver/admin; a draft only for its approver/admin author).
import { computed, ref } from "vue";
import { ApiError, commandsApi } from "@/api";
import type { ArgvPreview, CommandTestResult, CommandView } from "@/api";
import { asPackParams } from "@/lib/commandArgv";
import { runTone } from "@/lib/tone";
import ArgsForm from "@/components/form/ArgsForm.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import StatusPill from "@/components/StatusPill.vue";
import JsonViewer from "@/components/JsonViewer.vue";
import { ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";

const props = defineProps<{ command: CommandView }>();
const argsForm = ref<InstanceType<typeof ArgsForm> | null>(null);
const params = computed(() => asPackParams(props.command.params));
const preview = ref<ArgvPreview | null>(null);
const result = ref<CommandTestResult | null>(null);
const errors = ref<string[]>([]);
const running = ref(false);

function args(): Record<string, unknown> {
  return argsForm.value?.args ?? {};
}

async function showArgv(): Promise<void> {
  errors.value = [];
  try {
    preview.value = await commandsApi.argv(props.command.slug, args());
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
      <button type="button" :class="ghostButtonClass" @click="showArgv">argv preview</button>
      <button type="button" :class="primaryButtonClass" :disabled="running" @click="run">
        {{ running ? "running…" : "run on the server" }}
      </button>
    </div>
    <ValidationErrors :errors="errors" />
    <div v-if="preview" class="border border-border p-3">
      <div class="mb-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase">argv (nothing ran)</div>
      <ol v-if="preview.ok" class="flex flex-col gap-0.5 font-mono text-xs text-ink">
        <li v-for="(a, i) in preview.argv" :key="i"><span class="text-ink-faint">[{{ i }}]</span> {{ JSON.stringify(a) }}</li>
      </ol>
      <p v-else class="text-xs text-error">{{ preview.error }}</p>
    </div>
    <div v-if="result" class="flex flex-col gap-2 border border-border p-3">
      <div class="flex items-center gap-3">
        <StatusPill :label="result.outcome ?? result.status" :tone="runTone(result.status, result.outcome)" />
        <span v-if="result.draft" class="text-xs text-write">draft</span>
        <RouterLink :to="`/runs/${result.run_id}`" class="text-xs text-read hover:underline">run</RouterLink>
        <span v-if="result.value" class="font-mono text-xs text-ink-dim">
          exit {{ result.value.exit_code ?? "—" }} · signal {{ result.value.signal ?? "—" }} · {{ result.value.duration_ms }} ms
        </span>
      </div>
      <p v-if="result.error" class="text-xs text-error">{{ result.error }}</p>
      <template v-if="result.value">
        <div class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">
          stdout<span v-if="result.value.truncated.stdout"> · truncated</span>
        </div>
        <pre class="max-h-64 overflow-auto bg-surface-raised p-2 font-mono text-xs whitespace-pre-wrap">{{ result.value.stdout }}</pre>
        <div class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">
          stderr<span v-if="result.value.truncated.stderr"> · truncated</span>
        </div>
        <pre class="max-h-64 overflow-auto bg-surface-raised p-2 font-mono text-xs whitespace-pre-wrap">{{ result.value.stderr }}</pre>
      </template>
      <JsonViewer v-if="result.exec" :value="result.exec" />
    </div>
  </div>
</template>
