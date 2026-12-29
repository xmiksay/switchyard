<script setup lang="ts">
// An agent (Fáze 7): what it is, a preview of its prompt and workspace (every reader's), and a
// test run (approved: approver/admin; draft: its approver/admin author; personal: the owner). A
// session agent (Fáze 8) lists its sessions and starts new ones; its test opens a session.
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { errorMessages, ApiError, agentsApi } from "@/api";
import type { AgentPreview, AgentTestResult } from "@/api";
import { canWrite } from "@/lib/scope";
import { parseJsonField } from "@/lib/structured";
import { formatCost } from "@/lib/format";
import { runTone } from "@/lib/tone";
import { useSessionStore } from "@/stores/session";
import { useAgentsStore } from "@/stores/agents";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import StatusPill from "@/components/StatusPill.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";
import CodeEditor from "@/components/code/CodeEditor.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import AgentSessionsPanel from "@/components/chat/AgentSessionsPanel.vue";
import { fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";

const props = defineProps<{ slug: string }>();
const session = useSessionStore();
const store = useAgentsStore();
const router = useRouter();
const agent = store.bySlug(props.slug);
const prompt = ref("");
const skill = ref("");
const varsText = ref("{}");
const preview = ref<AgentPreview | null>(null);
const result = ref<AgentTestResult | null>(null);
const errors = ref<string[]>([]);
const running = ref(false);

onMounted(() => store.fetchOne(props.slug));

function args() {
  const vars = parseJsonField<Record<string, unknown>>("vars", varsText.value.trim() || "{}", "object");
  if ("error" in vars) throw new Error(vars.error);
  return { prompt: prompt.value || undefined, skill: skill.value || undefined, vars: vars.value };
}

async function call(test: boolean): Promise<void> {
  errors.value = [];
  running.value = test;
  try {
    if (test) {
      const r = await agentsApi.test(props.slug, args());
      // A session agent's test starts a session: its chat is its own page (Fáze 8).
      if (r.session_id) router.push(`/agents/${props.slug}/sessions/${r.session_id}`);
      else result.value = r;
    } else preview.value = await agentsApi.preview(props.slug, args());
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : [e instanceof Error ? e.message : "request failed"];
  } finally {
    running.value = false;
  }
}

async function remove(apply = false): Promise<void> {
  try {
    await store.remove(props.slug, { apply });
    router.push("/agents");
  } catch (e) {
    errors.value = errorMessages(e);
  }
}
</script>

<template>
  <LoadingState v-if="store.detailLoading && !agent" label="loading agent" />
  <ErrorState v-else-if="store.detailError" :message="store.detailError" @retry="() => store.fetchOne(props.slug)" />
  <div v-else-if="agent">
    <PageHeader :title="agent.slug" subtitle="agent — Claude Code on a runner" :back="{ to: '/agents', label: 'agents' }">
      <template #actions>
        <template v-if="canWrite(session.me, agent)">
          <RouterLink :to="`/agents/${agent.slug}/edit`" :class="ghostButtonClass">edit</RouterLink>
          <ConfirmButton label="delete" :pending="false" :alt="session.me?.can_apply && agent?.scope === 'space' ? 'delete now' : undefined" @confirm="remove()" @confirm-alt="remove(true)" />
        </template>
        <ScopeBadge :item="agent" />
      </template>
    </PageHeader>
    <ValidationErrors :errors="errors" />
    <DetailSection title="declared">
      <dl>
        <FieldRow v-if="agent.description" label="description">{{ agent.description }}</FieldRow>
        <FieldRow label="runs">
          <span class="text-xs">Claude Code ({{ agent.model }}{{ agent.effort ? `, ${agent.effort}` : "" }}) on a runner with labels
            <span class="font-mono">{{ agent.runner.labels.join(", ") || "any" }}</span>; tools
            <span class="font-mono">{{ (agent.allowed_tools ?? []).join(", ") || "default" }}</span>; endpoints
            <span class="font-mono">{{ (agent.endpoints ?? []).join(", ") || "none" }}</span></span>
        </FieldRow>
        <FieldRow label="budget">
          <span class="text-xs">{{ formatCost(agent.max_budget_usd) }} per run · daily {{ formatCost(agent.daily_budget_usd) }} · max concurrent {{ agent.max_concurrent ?? "—" }}</span>
        </FieldRow>
        <FieldRow label="skills"><span class="font-mono text-xs">{{ (agent.skills ?? []).join(", ") || "—" }}</span></FieldRow>
        <FieldRow label="vars"><span class="font-mono text-xs">{{ (agent.vars ?? []).join(", ") || "—" }}</span></FieldRow>
        <FieldRow label="mode">
          <span class="text-xs">{{ agent.mode ?? "oneshot" }}<template v-if="agent.mode === 'session'"> — idle {{ (agent.idle_timeout_ms ?? 0) / 1000 }} s, workspace kept {{ ((agent.workspace_ttl_ms ?? 86400000) / 3600000).toFixed(1) }} h</template></span>
        </FieldRow>
        <FieldRow v-if="agent.system_prompt" label="system prompt"><CodeBlock :code="agent.system_prompt" lang="markdown" /></FieldRow>
        <FieldRow label="prompt template"><CodeBlock :code="agent.prompt_template" lang="markdown" /></FieldRow>
        <FieldRow v-if="agent.mode !== 'session'" label="output schema"><DataViewer :value="agent.output_schema ?? null" /></FieldRow>
        <FieldRow v-if="agent.setup?.length" label="setup"><DataViewer :value="agent.setup" /></FieldRow>
      </dl>
    </DetailSection>
    <DetailSection v-if="agent.mode === 'session'" title="sessions">
      <AgentSessionsPanel :slug="agent.slug" />
    </DetailSection>
    <DetailSection title="preview and test run">
      <div class="flex flex-col gap-3">
        <textarea v-model="prompt" rows="3" placeholder="prompt (data, given as <input>)" :class="textareaClass" />
        <input v-model="skill" placeholder="skill (optional)" class="max-w-96 font-mono" :class="fieldClass" />
        <CodeEditor v-model="varsText" lang="structured" :rows="2" label="vars (param values, YAML or JSON)" />
        <div class="flex gap-3">
          <button type="button" :class="ghostButtonClass" @click="call(false)">preview</button>
          <button type="button" :class="primaryButtonClass" :disabled="running" @click="call(true)">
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
    </DetailSection>
  </div>
</template>
