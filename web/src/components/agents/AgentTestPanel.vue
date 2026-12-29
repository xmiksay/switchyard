<script setup lang="ts">
// An agent's preview (every reader's; runs nothing) and test run (approved: approver/admin;
// draft: its approver/admin author; personal: the owner). The test body's `vars` are the
// agent's **param values** — called "params" here, as the detail page's `vars` are scope
// variables (#51). A session agent's test opens its session's page.
import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { agentsApi, errorMessages } from "@/api";
import type { AgentArgs, AgentPreview, AgentTestResult, AgentView } from "@/api";
import { initialFields, paramValues, renderPrompt } from "@/lib/paramForm";
import type { ParamField } from "@/lib/paramForm";
import { formatCost } from "@/lib/format";
import { runTone } from "@/lib/tone";
import { fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import StatusPill from "@/components/StatusPill.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ParamValuesForm from "@/components/form/ParamValuesForm.vue";

const props = defineProps<{ agent: AgentView }>();
const router = useRouter();

const prompt = ref("");
const skill = ref("");
const fields = ref<Record<string, ParamField>>(initialFields(props.agent.params));
// A refreshed definition may bring other params: keep what was typed for the ones still there
// (an enum field holds its member's value, so a reordered `enum_values` cannot change what is sent).
watch(
  () => props.agent.params,
  (params) => (fields.value = { ...initialFields(params), ...pick(fields.value, params.map((p) => p.name)) }),
);
function pick(from: Record<string, ParamField>, names: string[]): Record<string, ParamField> {
  return Object.fromEntries(Object.entries(from).filter(([k]) => names.includes(k)));
}

const checked = computed(() => paramValues(props.agent.params, fields.value));
const invalid = computed(() => Object.keys(checked.value.errors).length > 0);
const rendered = computed(() =>
  renderPrompt(props.agent.prompt_template, checked.value.values, prompt.value, skill.value),
);

const preview = ref<AgentPreview | null>(null);
const result = ref<AgentTestResult | null>(null);
const errors = ref<string[]>([]);
const running = ref(false);

function args(): AgentArgs {
  return { prompt: prompt.value || undefined, skill: skill.value || undefined, vars: checked.value.values };
}

async function call(test: boolean): Promise<void> {
  errors.value = [];
  running.value = test;
  try {
    if (test) {
      const r = await agentsApi.test(props.agent.slug, args());
      if (r.session_id) router.push(`/agents/${props.agent.slug}/sessions/${r.session_id}`);
      else result.value = r;
    } else preview.value = await agentsApi.preview(props.agent.slug, args());
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    running.value = false;
  }
}

const labelClass = "text-[10px] tracking-[0.15em] text-ink-faint uppercase";
</script>

<template>
  <div class="flex flex-col gap-4">
    <ValidationErrors :errors="errors" />
    <div class="flex flex-col gap-1">
      <span :class="labelClass">params</span>
      <ParamValuesForm v-model:fields="fields" :params="agent.params" :errors="checked.errors" :warnings="checked.warnings" />
    </div>
    <label class="flex flex-col gap-1">
      <span :class="labelClass">skill</span>
      <select v-model="skill" class="max-w-96 font-mono" :class="fieldClass" data-test="skill">
        <option value="">none</option>
        <option v-for="s in agent.skills ?? []" :key="s" :value="s">{{ s }}</option>
      </select>
    </label>
    <label class="flex flex-col gap-1">
      <span :class="labelClass">prompt input (added to the template as &lt;input&gt; data; empty = the template alone)</span>
      <textarea v-model="prompt" rows="3" :placeholder="rendered" :class="textareaClass" data-test="prompt" />
    </label>
    <div class="flex flex-col gap-1">
      <span :class="labelClass">prompt the run gets</span>
      <CodeBlock :code="rendered" lang="markdown" />
    </div>
    <div class="flex gap-3">
      <button type="button" :class="ghostButtonClass" :disabled="invalid" @click="call(false)">preview</button>
      <button type="button" :class="primaryButtonClass" :disabled="running || invalid" @click="call(true)">
        {{ running ? "running…" : "run on a runner" }}
      </button>
    </div>
    <DataViewer v-if="preview" :value="preview" />
    <div v-if="result" class="flex flex-col gap-2 border border-border p-3">
      <div class="flex items-center gap-3">
        <StatusPill :label="result.outcome ?? result.status" :tone="runTone(result.status, result.outcome)" />
        <span v-if="result.draft" class="text-xs text-write">draft</span>
        <span class="text-xs text-ink-dim">cost {{ formatCost(result.cost_usd) }}</span>
        <RouterLink :to="`/runs/${result.run_id}`" class="text-xs text-read hover:underline">run</RouterLink>
      </div>
      <p v-if="result.error" class="text-xs text-error">{{ result.error }}</p>
      <DataViewer :value="result.value ?? null" />
    </div>
  </div>
</template>
