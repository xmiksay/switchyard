<script setup lang="ts">
// New/edit form for an agent (Fáze 7, 8). Scalars are fields; the output schema, setup steps and
// subagents are JSON (`lib/agents`). A session agent (Fáze 8) has an idle timeout and a
// workspace lifetime instead of an output schema (its result is fixed). Memory limits (#65) are
// sent only when they differ from the defaults (`lib/memory::memoryLimitsOf`), so an old hash
// holds; untouched, the loaded ones go back as they were. A space agent is a draft until approved — the approval shows
// what it may reach (endpoints, tools, runner labels).
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref } from "vue";
import { errorMessages } from "@/api";
import type { AgentSpec, ScopeKind, SetupStep, SubagentSpec } from "@/api";
import { useAgentsStore } from "@/stores/agents";
import { useSessionStore } from "@/stores/session";
import { AGENT_RUNTIMES, DEFAULT_RUNTIME, blankAgent, unknownPlaceholders } from "@/lib/agents";
import { imageProblems, runnerOf } from "@/lib/runnerImage";
import { slugError } from "@/lib/slug";
import { MEMORY_DEFAULTS, memoryLimitsOf } from "@/lib/memory";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import StringListEditor from "@/components/form/StringListEditor.vue";
import CommandParamEditor from "@/components/form/CommandParamEditor.vue";
import { fieldClass, primaryButtonClass } from "@/lib/formStyle";
import { formatStructured, parseJsonField } from "@/lib/structured";
import CodeEditor from "@/components/code/CodeEditor.vue";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("agent");
const store = useAgentsStore();
const session = useSessionStore();
const roles = session.me?.roles ?? [];
const scope = ref<ScopeKind>(roles.includes("editor") || roles.includes("admin") ? "space" : "personal");
const slugInput = ref(props.slug ?? "");
const form = ref<AgentSpec>(blankAgent());
const json = ref({ schema: "", setup: "", subagents: "" });
const lists = ref({
  endpoints: [] as string[],
  skills: [] as string[],
  allowed: [] as string[],
  disallowed: [] as string[],
  vars: [] as string[],
});
const labels = ref("");
const image = ref("");
/** Empty: the default (the placeholder). */
const memoryInput = ref<{ files: number | string; bytes: number | string }>({ files: "", bytes: "" });
let loadedMemory: { spec: AgentSpec["memory"]; input: string } = { spec: undefined, input: "" };
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");
const submitting = ref(false);
const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));
const placeholderProblems = computed(() =>
  unknownPlaceholders(form.value.prompt_template, form.value.params.map((p) => p.name)),
);

function load(a: AgentSpec): void {
  form.value = { ...a, mode: a.mode ?? "oneshot", runtime: a.runtime ?? DEFAULT_RUNTIME };
  json.value = {
    schema: formatStructured(a.output_schema ?? {}),
    setup: formatStructured(a.setup ?? []),
    subagents: formatStructured(a.subagents ?? {}),
  };
  lists.value = {
    endpoints: [...(a.endpoints ?? [])],
    skills: [...(a.skills ?? [])],
    allowed: [...(a.allowed_tools ?? [])],
    disallowed: [...(a.disallowed_tools ?? [])],
    vars: [...(a.vars ?? [])],
  };
  labels.value = a.runner.labels.join(", ");
  image.value = a.runner.image ?? "";
  memoryInput.value = { files: a.memory?.max_files ?? "", bytes: a.memory?.max_bytes ?? "" };
  loadedMemory = { spec: a.memory, input: JSON.stringify(memoryInput.value) };
}

function memoryOf(): AgentSpec["memory"] {
  if (JSON.stringify(memoryInput.value) === loadedMemory.input) return loadedMemory.spec;
  return memoryLimitsOf(memoryInput.value.files, memoryInput.value.bytes);
}

onMounted(async () => {
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      load(existing);
      scope.value = existing.scope;
    }
    loading.value = false;
  } else {
    load(blankAgent());
  }
});

function collect(): string[] {
  const session = form.value.mode === "session";
  const schema = session
    ? { value: null }
    : parseJsonField<Record<string, unknown> | boolean>("output schema", json.value.schema, "schema");
  const setup = parseJsonField<SetupStep[]>("setup", json.value.setup, "array");
  const subagents = parseJsonField<Record<string, SubagentSpec>>("subagents", json.value.subagents, "object");
  const problems = [schema, setup, subagents].flatMap((r) => ("error" in r ? [r.error] : []));
  if (problems.length) return problems;
  const clean = (l: string[]) => l.map((x) => x.trim()).filter(Boolean);
  form.value = {
    ...form.value,
    output_schema: "value" in schema ? schema.value : {},
    idle_timeout_ms: session ? form.value.idle_timeout_ms : undefined,
    workspace_ttl_ms: session ? form.value.workspace_ttl_ms : undefined,
    setup: "value" in setup ? setup.value : [],
    subagents: "value" in subagents ? subagents.value : {},
    endpoints: clean(lists.value.endpoints),
    skills: clean(lists.value.skills),
    allowed_tools: clean(lists.value.allowed),
    disallowed_tools: clean(lists.value.disallowed),
    vars: clean(lists.value.vars),
    runner: runnerOf(labels.value, image.value),
    memory: memoryOf(),
  };
  return imageProblems(form.value.runner, scope.value);
}

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply) && scope.value === "space");

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  errors.value = collect();
  if (errors.value.length) return;
  submitting.value = true;
  try {
    const slug = props.mode === "create" ? slugInput.value : props.slug!;
    if (props.mode === "create") await store.create(slug, { ...form.value, scope: scope.value }, { apply });
    else await store.update(slug, form.value, { apply });
    await finishTags(slug, {
      created: props.mode === "create",
      done: `/agents/${slug}`,
      edit: `/agents/${slug}/edit`,
    });
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading agent" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Agent' : `Edit ${props.slug}`"
      subtitle="agent — Claude Code once on a runner; a space agent runs only once approved"
      :back="{ to: '/agents', label: 'agents' }"
    />
    <ValidationErrors :errors="errors" />
    <form class="flex flex-col gap-6" @submit.prevent="submit(false)">
      <DetailSection title="basics">
        <div class="grid grid-cols-2 gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="font-mono" :class="fieldClass" placeholder="pr-reviewer" />
          </FormField>
          <FormField v-if="mode === 'create'" label="scope">
            <select v-model="scope" :class="fieldClass">
              <option value="space">space (approved, space runners)</option>
              <option value="personal">personal (your runners)</option>
            </select>
          </FormField>
          <FormField label="runtime">
            <select v-model="form.runtime" :class="fieldClass">
              <option v-for="r in AGENT_RUNTIMES" :key="r.value" :value="r.value">{{ r.label }}</option>
            </select>
          </FormField>
          <FormField label="model" required><input v-model="form.model" class="font-mono" :class="fieldClass" /></FormField>
          <FormField label="mode">
            <select v-model="form.mode" :class="fieldClass">
              <option value="oneshot">oneshot (a result against its schema)</option>
              <option value="session">session (a chat; messages continue it)</option>
            </select>
          </FormField>
          <template v-if="form.mode === 'session'">
            <FormField label="idle timeout (ms) — ends the run after a turn with no message" required>
              <input v-model.number="form.idle_timeout_ms" type="number" placeholder="600000" :class="fieldClass" />
            </FormField>
            <FormField label="workspace kept (ms) — a message continues it until then">
              <input v-model.number="form.workspace_ttl_ms" type="number" placeholder="86400000" :class="fieldClass" />
            </FormField>
          </template>
          <FormField label="effort">
            <select v-model="form.effort" :class="fieldClass">
              <option :value="undefined">—</option>
              <option v-for="e in ['low', 'medium', 'high', 'xhigh', 'max']" :key="e" :value="e">{{ e }}</option>
            </select>
          </FormField>
          <FormField label="max budget per run (USD)" required>
            <input v-model.number="form.max_budget_usd" type="number" step="0.01" :class="fieldClass" />
          </FormField>
          <FormField label="daily budget (USD)">
            <input v-model.number="form.daily_budget_usd" type="number" step="0.01" :class="fieldClass" />
          </FormField>
          <FormField label="max concurrent runs"><input v-model.number="form.max_concurrent" type="number" :class="fieldClass" /></FormField>
          <FormField label="description"><input v-model="form.description" :class="fieldClass" /></FormField>
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>
      <DetailSection title="prompt">
        <FormField label="system prompt (appended)">
          <CodeEditor
            :model-value="form.system_prompt ?? ''"
            lang="markdown"
            :rows="3"
            label="system prompt"
            @update:model-value="(v) => (form.system_prompt = v || undefined)"
          />
        </FormField>
        <FormField label="prompt template ({{param}} from the vars; the caller's prompt follows as <input>)">
          <CodeEditor v-model="form.prompt_template" lang="markdown" :rows="4" label="prompt template" />
        </FormField>
        <p v-if="placeholderProblems.length" class="text-xs text-error">no param named {{ placeholderProblems.join(", ") }}</p>
        <div class="mt-3"><CommandParamEditor v-model="form.params" /></div>
      </DetailSection>
      <DetailSection v-if="form.mode !== 'session'" title="result (output schema, JSON Schema as YAML or JSON)">
        <CodeEditor v-model="json.schema" lang="structured" :rows="6" label="output schema" />
      </DetailSection>
      <DetailSection title="reach">
        <div class="grid grid-cols-2 gap-4">
          <FormField label="endpoints (over MCP, as mcp__sy-<endpoint>__<tool>)"><StringListEditor v-model="lists.endpoints" mono placeholder="github-ro" /></FormField>
          <FormField label="skills"><StringListEditor v-model="lists.skills" mono placeholder="review-pr" /></FormField>
          <FormField label="allowed tools"><StringListEditor v-model="lists.allowed" mono placeholder="Read" /></FormField>
          <FormField label="disallowed tools (AskUserQuestion always)"><StringListEditor v-model="lists.disallowed" mono placeholder="WebFetch" /></FormField>
          <FormField label="vars (secret scope variables the process receives, by name)"><StringListEditor v-model="lists.vars" mono placeholder="GITHUB_TOKEN" /></FormField>
          <FormField label="permission mode">
            <select v-model="form.permission_mode" :class="fieldClass">
              <option v-for="m in ['default', 'acceptEdits', 'plan', 'bypassPermissions']" :key="m" :value="m">{{ m }}</option>
            </select>
          </FormField>
        </div>
        <FormField label="subagents (YAML or JSON: name → {description, prompt, model?, tools?})">
          <CodeEditor v-model="json.subagents" lang="structured" :rows="5" label="subagents" />
        </FormField>
      </DetailSection>
      <DetailSection title="setup (YAML or JSON steps: checkout / run)">
        <p class="mb-3 text-xs text-ink-dim">
          <code>{"checkout": {"url", "ref", "path", "auth"}}</code> — <code>{param}</code> in the URL's path takes a param
          with a pattern (the origin stays the instance's) — and <code>{"run": {"script": [..], "max_duration_ms"}}</code>.
        </p>
        <CodeEditor v-model="json.setup" lang="structured" :rows="5" label="setup" />
      </DetailSection>
      <DetailSection title="runner and limits">
        <div class="grid grid-cols-3 gap-4">
          <FormField label="runner labels (comma-separated)"><input v-model="labels" class="font-mono" :class="fieldClass" /></FormField>
          <FormField label="image (k8s Job; space only, no labels)"><input v-model="image" class="font-mono" :class="fieldClass" placeholder="node:22-slim" /></FormField>
          <p v-if="image && !session.me?.k8s" class="col-span-3 text-xs text-error">
            This server has no k8s pool (<code>SY_K8S_NAMESPACE</code>): a run fails <code>k8s_disabled</code>.
          </p>
          <FormField label="max duration (ms)" required><input v-model.number="form.max_duration_ms" type="number" :class="fieldClass" /></FormField>
          <FormField label="queue ttl (ms)" required><input v-model.number="form.queue_ttl_ms" type="number" :class="fieldClass" /></FormField>
          <FormField label="memory: max files (0 turns memory off)">
            <input v-model.number="memoryInput.files" type="number" min="0" :placeholder="String(MEMORY_DEFAULTS.max_files)" :class="fieldClass" />
          </FormField>
          <FormField label="memory: max bytes">
            <input v-model.number="memoryInput.bytes" type="number" min="1" :placeholder="String(MEMORY_DEFAULTS.max_bytes)" :class="fieldClass" />
          </FormField>
        </div>
      </DetailSection>
      <div><button type="submit" :disabled="submitting" :class="primaryButtonClass">{{ submitting ? "saving…" : "save draft" }}</button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button></div>
    </form>
  </div>
</template>
