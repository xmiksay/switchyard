<script setup lang="ts">
// What a command's or agent's run was given (#51), as the server recorded it before the job went
// to a runner: an agent's rendered prompt, its params, reach, files and environment; a command's
// rendered script; the setup of both with each step's result (a checkout's commit). Every secret
// was masked by the server (`***`, a checkout's credential only as a flag) — this shows the
// record as it is, its `marks` (masked, a hidden secret, a truncation, script state) as badges. Nothing
// at all when the run has no recorded inputs.
import { computed } from "vue";
import type { RunInputs, RunStatus } from "@/api";
import { formatMillis } from "@/lib/format";
import { snapshotTemplate } from "@/lib/runInputs";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import NameValueTable from "./NameValueTable.vue";
import RunSetupSteps from "./RunSetupSteps.vue";
import MarkedCode from "./MarkedCode.vue";
import RunPrompt from "./RunPrompt.vue";

const props = defineProps<{ inputs: RunInputs | null; input: unknown; status: RunStatus; snapshot: unknown }>();

/** The run's param values: an agent's `vars`, a command's whole (redacted) input. */
const params = computed<Record<string, unknown>>(() => {
  const input = props.inputs?.kind === "agent" ? (props.input as { vars?: unknown } | null)?.vars : props.input;
  return input && typeof input === "object" && !Array.isArray(input) ? (input as Record<string, unknown>) : {};
});
const skill = computed(() => {
  const s = (props.input as { skill?: unknown } | null)?.skill;
  return typeof s === "string" && s ? s : null;
});
const reach = computed(() => (props.inputs?.kind === "agent" ? Object.entries(props.inputs.reach) : []));
</script>

<template>
  <DetailSection v-if="inputs" title="inputs">
    <dl>
      <template v-if="inputs.kind === 'agent'">
        <FieldRow label="prompt">
          <RunPrompt :prompt="inputs.prompt" :template="snapshotTemplate(snapshot)" :vars="params" :skill="skill" :marks="inputs.marks" />
        </FieldRow>
        <FieldRow v-if="inputs.system_prompt" label="system prompt">
          <details>
            <summary class="cursor-pointer text-xs text-ink-dim hover:text-read">show</summary>
            <MarkedCode class="mt-1" :code="inputs.system_prompt" lang="markdown" at="/system_prompt" :marks="inputs.marks" />
          </details>
        </FieldRow>
      </template>
      <FieldRow v-else label="script">
        <MarkedCode v-if="inputs.script" :code="inputs.script" lang="shell" at="/script" :marks="inputs.marks" />
        <span v-else class="text-xs text-ink-faint italic">none</span>
      </FieldRow>
      <FieldRow label="params"><NameValueTable :entries="params" empty="no params" /></FieldRow>
      <template v-if="inputs.kind === 'agent'">
        <FieldRow label="model">
          <span class="font-mono text-xs">{{ inputs.model }}</span>
          <span class="ml-2 text-xs text-ink-dim">effort {{ inputs.effort ?? "default" }} · budget ${{ inputs.max_budget_usd }} · mode {{ inputs.permission_mode }}</span>
        </FieldRow>
        <FieldRow v-if="inputs.session" label="session">
          <span class="font-mono text-xs">{{ inputs.session.session_id }}</span>
          <span class="ml-2 text-xs text-ink-dim">{{ inputs.session.resumed ? "resumed" : "new" }}</span>
        </FieldRow>
        <FieldRow label="reach">
          <ul v-if="reach.length" class="flex flex-col gap-1 text-xs" data-reach>
            <li v-for="[endpoint, tools] in reach" :key="endpoint">
              <RouterLink :to="`/endpoints/${endpoint}`" class="font-mono text-read hover:underline">{{ endpoint }}</RouterLink>
              <span class="ml-2 font-mono text-ink-dim">{{ tools.join(", ") || "no tools" }}</span>
            </li>
          </ul>
          <span v-else class="text-xs text-ink-faint">no endpoints</span>
        </FieldRow>
        <FieldRow label="allowed tools"><span class="font-mono text-xs">{{ inputs.allowed_tools.join(", ") || "—" }}</span></FieldRow>
        <FieldRow label="disallowed tools"><span class="font-mono text-xs">{{ inputs.disallowed_tools.join(", ") || "—" }}</span></FieldRow>
        <FieldRow label="files">
          <ul v-if="inputs.files.length" class="font-mono text-xs">
            <li v-for="f in inputs.files" :key="f">{{ f }}</li>
          </ul>
          <span v-else class="text-xs text-ink-faint">none</span>
        </FieldRow>
      </template>
      <FieldRow v-else label="state">{{ inputs.state_file ? "reads and writes script state ($SY_STATE)" : "none" }}</FieldRow>
      <FieldRow label="environment"><NameValueTable :entries="inputs.env" empty="none" at="/env" :marks="inputs.marks" /></FieldRow>
      <FieldRow label="setup"><RunSetupSteps :steps="inputs.setup" :status="status" :marks="inputs.marks" /></FieldRow>
      <FieldRow label="max duration">{{ formatMillis(inputs.max_duration_ms) }}</FieldRow>
    </dl>
  </DetailSection>
</template>
