<script setup lang="ts">
// New/edit form for a `PackCommand` (Fáze 4, Fáze 6): shell lines run as one `/bin/sh -e` script
// on a runner the labels select. A space command is a draft until approved (the approval screen
// names the runner labels); a personal one is saved at once and runs on its owner's runners.
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref } from "vue";
import { errorMessages } from "@/api";
import { varsApi } from "@/api";
import type { Access, PackCommand, VarView } from "@/api";
import { useCommandsStore } from "@/stores/commands";
import { useSessionStore } from "@/stores/session";
import type { ScopeKind } from "@/api";
import { asPackParams, variableProblems } from "@/lib/commandScript";
import { imageProblems, runnerOf } from "@/lib/runnerImage";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import StringListEditor from "@/components/form/StringListEditor.vue";
import KeyValueEditor from "@/components/form/KeyValueEditor.vue";
import CommandParamEditor from "@/components/form/CommandParamEditor.vue";
import InputSchemaPreview from "@/components/form/InputSchemaPreview.vue";
import { fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";
import { declaredAccess } from "@/lib/tone";
import AccessField from "@/components/form/AccessField.vue";
import { formatStructured, parseJsonField } from "@/lib/structured";
import CodeEditor from "@/components/code/CodeEditor.vue";
import CommandScriptField from "@/components/form/CommandScriptField.vue";
import type { SetupStep } from "@/api";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("command");
const store = useCommandsStore();
const session = useSessionStore();
const roles = session.me?.roles ?? [];
const scope = ref<ScopeKind>(roles.includes("editor") || roles.includes("admin") ? "space" : "personal");

function blank(): PackCommand {
  return {
    script: [],
    params: [],
    env: {},
    vars: [],
    runner: { labels: [] },
    max_duration_ms: 30000,
    queue_ttl_ms: 60000,
    max_output_bytes: 65536,
    setup: [],
    output_schema: {},
    state: { read: [], write: [] },
    access: "write",
  };
}

const slugInput = ref(props.slug ?? "");
const form = ref<PackCommand>(blank());
const submitting = ref(false);
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");
// `vars` names scope variables of the command's own scope (Fáze 12); their values are set on the
// Variables page and never shown.
const scopeVars = ref<VarView[]>([]);
const available = computed(() => scopeVars.value.filter((v) => v.scope === scope.value).map((v) => v.name));
const problems = computed(() => [
  ...variableProblems(form.value.params, form.value.env ?? {}, form.value.vars ?? [], form.value.runner.labels),
  ...imageProblems(form.value.runner, scope.value),
]);
const labelsText = computed({
  get: () => form.value.runner.labels.join(", "),
  set: (v: string) => (form.value.runner = runnerOf(v, form.value.runner.image ?? "")),
});
const imageText = computed({
  get: () => form.value.runner.image ?? "",
  set: (v: string) => (form.value.runner = runnerOf(form.value.runner.labels.join(","), v)),
});
const env = computed({
  get: () => form.value.env ?? {},
  set: (v: Record<string, string>) => (form.value.env = v),
});
const vars = computed({
  get: () => form.value.vars ?? [],
  set: (v: string[]) => (form.value.vars = v),
});
const seconds = (key: "max_duration_ms" | "queue_ttl_ms") =>
  computed({
    get: () => form.value[key] / 1000,
    set: (v: number) => (form.value[key] = Math.round(v * 1000)),
  });
const maxDuration = seconds("max_duration_ms");
const queueTtl = seconds("queue_ttl_ms");

onMounted(async () => {
  scopeVars.value = await varsApi.list().catch(() => []);
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      // Absent on the wire means write; keep it explicit so a read → write edit sends "write".
      form.value = { ...existing, access: declaredAccess(existing) };
      scope.value = existing.scope;
      loadContract(existing);
    }
    loading.value = false;
  }
});

const access = computed({
  get: () => declaredAccess(form.value),
  set: (v: Access) => (form.value.access = v),
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));

// Fáze 7: the output contract, setup steps and state keys, edited as YAML or JSON / lists.
const schemaText = ref("{}");
const setupText = ref("[]");
const stateRead = ref<string[]>([]);
const stateWrite = ref<string[]>([]);
function loadContract(c: PackCommand): void {
  schemaText.value = formatStructured(c.output_schema ?? {});
  setupText.value = formatStructured(c.setup ?? []);
  stateRead.value = [...(c.state?.read ?? [])];
  stateWrite.value = [...(c.state?.write ?? [])];
}
function applyContract(): string[] {
  const schema = parseJsonField<PackCommand["output_schema"]>("output schema", schemaText.value, "schema");
  const setup = parseJsonField<SetupStep[]>("setup", setupText.value, "array");
  const problems = ["error" in schema ? schema.error : "", "error" in setup ? setup.error : ""].filter(Boolean);
  if ("value" in schema) form.value.output_schema = schema.value;
  if ("value" in setup) form.value.setup = setup.value;
  form.value.state = { read: stateRead.value.filter(Boolean), write: stateWrite.value.filter(Boolean) };
  return problems;
}

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply) && scope.value === "space");

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  errors.value = applyContract();
  if (errors.value.length) return;
  submitting.value = true;
  try {
    if (props.mode === "create") {
      await store.create(slugInput.value, { ...form.value, scope: scope.value }, { apply });
      await finishTags(slugInput.value, {
        created: true,
        done: `/commands/${slugInput.value}`,
        edit: `/commands/${slugInput.value}/edit`,
      });
    } else if (props.slug) {
      await store.update(props.slug, form.value, { apply });
      await finishTags(props.slug, {
        created: false,
        done: `/commands/${props.slug}`,
        edit: `/commands/${props.slug}/edit`,
      });
    }
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading command" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Command' : `Edit ${props.slug}`"
      :subtitle="
        scope === 'space'
          ? 'command — a space draft; it runs on a space runner only once approved'
          : 'command — personal; it runs on your own runners'
      "
      :back="{ to: mode === 'create' ? '/commands' : `/commands/${props.slug}`, label: mode === 'create' ? 'commands' : props.slug! }"
    />

    <ValidationErrors :errors="errors" />

    <form class="flex flex-col gap-6" @submit.prevent="submit(false)">
      <DetailSection title="identity">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="dig" />
          </FormField>
          <p v-else class="font-mono text-sm text-ink">{{ props.slug }}</p>
          <FormField v-if="mode === 'create'" label="scope">
            <select v-model="scope" class="max-w-48" :class="fieldClass">
              <option value="space">space (approved, space runners)</option>
              <option value="personal">personal (your runners)</option>
            </select>
          </FormField>
          <FormField label="description">
            <textarea v-model="form.description" rows="2" :class="textareaClass" />
          </FormField>
          <AccessField v-model="access" kind="command" />
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>

      <DetailSection title="script">
        <p class="mb-3 text-xs text-ink-dim">
          Shell lines, run in order as one <code>/bin/sh -e</code> script (like a CI job): variables and <code>cd</code>
          carry over, the first failing line ends it with its exit code, each line is echoed to stdout as
          <code>$ line</code>. Parameters arrive only as environment variables of their name (<code>"$name"</code>) —
          never as text in the script. Blank lines are only separators and are dropped.
        </p>
        <CommandScriptField v-model="form.script" />
        <ul v-if="problems.length" class="mt-2 flex flex-col gap-0.5 text-xs text-error">
          <li v-for="p in problems" :key="p">{{ p }}</li>
        </ul>
      </DetailSection>

      <DetailSection title="runner">
        <FormField label="labels (comma-separated; a runner needs every one)">
          <input v-model="labelsText" class="max-w-96 font-mono" :class="fieldClass" placeholder="linux, dig" />
        </FormField>
        <p class="mt-1 text-xs text-ink-dim">
          No labels: any runner of the command's scope. With no such runner online the run waits its queue ttl, then
          expires.
        </p>
        <FormField label="image (k8s Job; space only, no labels)">
          <input v-model="imageText" class="max-w-96 font-mono" :class="fieldClass" placeholder="busybox:1.36" />
        </FormField>
        <p class="mt-1 text-xs text-ink-dim">
          With an image the command runs in a k8s Job of that image, and only there; approving it approves the image
          (pin a digest: <code>@sha256:…</code>).
        </p>
        <p v-if="form.runner.image && !session.me?.k8s" class="mt-1 text-xs text-error">
          This server has no k8s pool (<code>SY_K8S_NAMESPACE</code>): a run fails <code>k8s_disabled</code>.
        </p>
      </DetailSection>

      <DetailSection title="parameters">
        <CommandParamEditor v-model="form.params" />
      </DetailSection>

      <DetailSection title="generated input schema">
        <InputSchemaPreview :params="asPackParams(form.params)" />
      </DetailSection>

      <DetailSection title="environment">
        <p class="mb-3 text-xs text-ink-dim">
          The process starts with an empty environment (only PATH, HOME, TMPDIR, LANG, SY_RUN_ID, SY_COMMAND and the
          parameters). Static values are not secrets — they are versioned and shown in every diff.
        </p>
        <KeyValueEditor v-model="env" />
        <p class="mt-4 mb-2 text-xs text-ink-dim">
          vars — secret variables of the command's own scope, by name (set on the
          <RouterLink to="/vars" class="underline">Variables</RouterLink> page); masked as *** in all output. A
          variable that is not set refuses the run before it starts. Set in this scope:
          <span class="font-mono">{{ available.join(", ") || "none" }}</span>
        </p>
        <StringListEditor v-model="vars" mono placeholder="GITHUB_TOKEN" />
      </DetailSection>

      <DetailSection title="result (output schema)">
        <p class="mb-3 text-xs text-ink-dim">
          The script returns its value by writing strict JSON to <code>"$SY_RESULT"</code> (e.g.
          <code>printf '"ok"' &gt; "$SY_RESULT"</code>). It is checked against this JSON Schema and is what every
          caller gets — MCP, HTTP and <code>command()</code>; the log and exit code stay in the run's detail.
          <code>{}</code> accepts anything (<code>null</code> when nothing was written).
        </p>
        <CodeEditor v-model="schemaText" lang="structured" :rows="6" label="output schema" />
      </DetailSection>

      <DetailSection title="setup">
        <p class="mb-3 text-xs text-ink-dim">
          Steps run in the workspace before the script: <code>{"checkout": {"url", "ref", "path", "auth"}}</code> (the
          instance's token only for that git, its origin must be the URL's; <code>{param}</code> in the URL's path
          takes a param with a pattern) and
          <code>{"run": {"script": [..], "max_duration_ms"}}</code>.
        </p>
        <CodeEditor v-model="setupText" lang="structured" :rows="6" label="setup" />
      </DetailSection>

      <DetailSection title="state">
        <p class="mb-3 text-xs text-ink-dim">
          <code>ns/key</code> entries. A read key arrives as <code>SY_STATE_&lt;NS&gt;_&lt;KEY&gt;</code> (JSON); a write key is
          set by a <code>ns/key=&lt;JSON&gt;</code> line in <code>"$SY_STATE"</code>, applied only when the run succeeds.
        </p>
        <div class="grid grid-cols-2 gap-4">
          <FormField label="read"><StringListEditor v-model="stateRead" mono placeholder="ci/last-sha" /></FormField>
          <FormField label="write"><StringListEditor v-model="stateWrite" mono placeholder="ci/last-sha" /></FormField>
        </div>
      </DetailSection>

      <DetailSection title="limits">
        <div class="grid grid-cols-3 gap-4">
          <FormField label="max duration (s)" required>
            <input v-model.number="maxDuration" type="number" min="1" :class="fieldClass" />
          </FormField>
          <FormField label="queue ttl (s)" required>
            <input v-model.number="queueTtl" type="number" min="1" :class="fieldClass" />
          </FormField>
          <FormField label="max output (bytes per stream)" required>
            <input v-model.number="form.max_output_bytes" type="number" min="1024" :class="fieldClass" />
          </FormField>
        </div>
      </DetailSection>

      <div class="flex items-center gap-3">
        <button type="submit" :disabled="submitting" :class="primaryButtonClass">
          {{ submitting ? "saving…" : "save draft" }}
        </button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button>
        <RouterLink :to="mode === 'create' ? '/commands' : `/commands/${props.slug}`" :class="ghostButtonClass">cancel</RouterLink>
      </div>
    </form>
  </div>
</template>
