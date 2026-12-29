<script setup lang="ts">
// New/edit form for a `PackScript`: source, its instances manifest (I1 — the only instances
// `api(instance, method, args)` can ever reach), params and budgets.
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref } from "vue";
import { useRoute } from "vue-router";
import { useSessionStore } from "@/stores/session";
import { errorMessages } from "@/api";
import type { PackScript } from "@/api";
import { useScriptsStore } from "@/stores/scripts";
import { useInstancesStore } from "@/stores/instances";
import { useEndpointsStore } from "@/stores/endpoints";
import { useCommandsStore } from "@/stores/commands";
import { reachableEndpoints } from "@/lib/endpointItems";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ParamEditor from "@/components/form/ParamEditor.vue";
import AccessField from "@/components/form/AccessField.vue";
import BudgetsEditor from "@/components/form/BudgetsEditor.vue";
import InputSchemaPreview from "@/components/form/InputSchemaPreview.vue";
import { checkboxClass, fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";
import { accessTone, declaredAccess } from "@/lib/tone";
import StatusPill from "@/components/StatusPill.vue";
import { formatStructured, parseJsonField } from "@/lib/structured";
import CodeEditor from "@/components/code/CodeEditor.vue";
import { takeHandedMark } from "@/lib/editor/marks";
import type { EditorMark } from "@/lib/editor/marks";
import ScopeSelect from "@/components/ScopeSelect.vue";
import type { Access, ScopeKind } from "@/api";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const session = useSessionStore();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("script");
const store = useScriptsStore();
const instances = useInstancesStore();
const endpoints = useEndpointsStore();
const commands = useCommandsStore();

function toggleCommand(slug: string, on: boolean): void {
  const rest = (form.value.commands ?? []).filter((s) => s !== slug);
  form.value.commands = on ? [...rest, slug].sort() : rest;
}

function blank(): PackScript {
  return { source: "", params: [], instances: [], budgets: {}, description: undefined, output_schema: {}, access: "write" };
}

function toggleEndpoint(slug: string, on: boolean): void {
  const rest = (form.value.endpoints ?? []).filter((s) => s !== slug);
  form.value.endpoints = on ? [...rest, slug].sort() : rest;
}

function toggleInstance(slug: string, on: boolean): void {
  const rest = form.value.instances.filter((s) => s !== slug);
  form.value.instances = on ? [...rest, slug].sort() : rest;
}

const slugInput = ref(props.slug ?? "");
const scope = ref<ScopeKind>("personal");
const form = ref<PackScript>(blank());
const submitting = ref(false);
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");
// A failed test's position, handed over by the test panel's "show in editor" (#59): taken once, in
// setup, so a reload or a later visit shows none.
const handedMark = props.mode === "edit" ? takeHandedMark(useRoute().path) : null;
const marks = ref<EditorMark[]>([]);

onMounted(async () => {
  await Promise.all([instances.fetchList(), endpoints.fetchList(), commands.fetchList()]);
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      // Absent on the wire means write; keep it explicit so a read → write edit sends "write".
      form.value = { ...existing, access: declaredAccess(existing) };
      scope.value = existing.scope;
      schemaText.value = formatStructured(existing.output_schema);
      marks.value = handedMark ? [handedMark] : [];
    }
    loading.value = false;
  } else {
    form.value = blank();
  }
});

const SOURCE_PLACEHOLDER = 'let listing = api("crm", "list", #{}).await?;\n#{ "count": listing.len() }';

// The output contract is mandatory (Fáze 11); `{}` (or `true`) accepts any value.
const schemaText = ref("{}");
function applySchema(): string[] {
  const schema = parseJsonField<PackScript["output_schema"]>("output schema", schemaText.value, "schema");
  if ("error" in schema) return [schema.error];
  form.value.output_schema = schema.value;
  return [];
}

const access = computed({
  get: () => declaredAccess(form.value),
  set: (v: Access) => (form.value.access = v),
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply) && scope.value === "space");

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  errors.value = applySchema();
  if (errors.value.length) return;
  submitting.value = true;
  try {
    if (props.mode === "create") {
      await store.create(slugInput.value, { ...form.value, scope: scope.value }, { apply });
      await finishTags(slugInput.value, {
        created: true,
        done: `/scripts/${slugInput.value}`,
        edit: `/scripts/${slugInput.value}/edit`,
      });
    } else if (props.slug) {
      await store.update(props.slug, form.value, { apply });
      marks.value = []; // the saved source is no longer the one that failed
      await finishTags(props.slug, {
        created: false,
        done: `/scripts/${props.slug}`,
        edit: `/scripts/${props.slug}/edit`,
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
  <LoadingState v-if="loading" label="loading script" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Script' : `Edit ${props.slug}`"
      subtitle="script — Rune compositions of declared api_calls, never raw HTTP (I1)"
      :back="{ to: mode === 'create' ? '/scripts' : `/scripts/${props.slug}`, label: mode === 'create' ? 'scripts' : props.slug! }"
    />

    <ValidationErrors :errors="errors" />

    <form class="flex flex-col gap-6" @submit.prevent="submit(false)">
      <DetailSection title="identity">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="my-script" />
          </FormField>
          <FormField v-if="mode === 'create'" label="scope">
            <ScopeSelect v-model="scope" />
          </FormField>
          <p v-else class="font-mono text-sm text-ink">{{ props.slug }}</p>
          <FormField label="description">
            <textarea v-model="form.description" rows="2" :class="textareaClass" />
          </FormField>
          <AccessField v-model="access" kind="script" />
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>

      <DetailSection title="instances (I1)">
        <p class="mb-3 text-xs text-ink-dim">
          The only instances this script can call — `api("instance", "method", #{..})` in the
          source below reaches their methods, never an arbitrary URL.
        </p>
        <div class="flex flex-col gap-1.5">
          <label v-for="i in instances.items.filter((i) => i.scope === scope)" :key="i.slug" class="flex items-center gap-2 text-sm text-ink-dim">
            <input
              type="checkbox"
              :class="checkboxClass"
              :checked="form.instances.includes(i.slug)"
              @change="toggleInstance(i.slug, ($event.target as HTMLInputElement).checked)"
            />
            <span class="font-mono">{{ i.slug }}</span>
            <span class="text-xs text-ink-faint">{{ i.service }}</span>
          </label>
        </div>
      </DetailSection>

      <DetailSection title="endpoints">
        <p class="mb-3 text-xs text-ink-dim">
          The endpoints `endpoint("endpoint", "tool", #{..})` may call — each tool under that endpoint's own ceiling and
          aliases, as a child run. A personal script may call a space endpoint only while you may call it.
        </p>
        <div class="flex flex-col gap-1.5">
          <label
            v-for="ep in reachableEndpoints(endpoints.items, scope)"
            :key="ep.slug"
            class="flex items-center gap-2 text-sm text-ink-dim"
          >
            <input
              type="checkbox"
              :class="checkboxClass"
              :checked="(form.endpoints ?? []).includes(ep.slug)"
              @change="toggleEndpoint(ep.slug, ($event.target as HTMLInputElement).checked)"
            />
            <span class="font-mono">{{ ep.slug }}</span>
            <span class="text-xs text-ink-faint">{{ ep.scope }}</span>
          </label>
        </div>
      </DetailSection>

      <DetailSection v-if="scope === 'space'" title="commands">
        <p class="mb-3 text-xs text-ink-dim">
          The commands `command("slug", #{..})` may run — each as a child run, a process on a runner. A read script
          may run only read commands. Only a space script names commands.
        </p>
        <div class="flex flex-col gap-1.5">
          <label v-for="c in commands.items" :key="c.slug" class="flex items-center gap-2 text-sm text-ink-dim">
            <input
              type="checkbox"
              :class="checkboxClass"
              :checked="(form.commands ?? []).includes(c.slug)"
              @change="toggleCommand(c.slug, ($event.target as HTMLInputElement).checked)"
            />
            <span class="font-mono">{{ c.slug }}</span>
            <StatusPill :label="declaredAccess(c)" :tone="accessTone(declaredAccess(c))" />
            <span class="font-mono text-xs text-ink-faint">{{ c.script[0] }}</span>
          </label>
          <p v-if="commands.items.length === 0" class="text-xs text-ink-faint italic">no commands</p>
        </div>
      </DetailSection>

      <DetailSection title="source">
        <p v-if="marks[0]" class="mb-2 text-xs text-error" role="note">
          the last test failed at line {{ marks[0].line }}<template v-if="marks[0].column">, column {{ marks[0].column }}</template>:
          {{ marks[0].message }}
        </p>
        <CodeEditor
          v-model="form.source"
          lang="rune"
          :marks="marks"
          :rows="16"
          label="source"
          :placeholder="SOURCE_PLACEHOLDER"
        />
      </DetailSection>

      <DetailSection title="parameters">
        <p class="mb-3 text-xs text-ink-dim">Every script param binds locally — never into an HTTP request directly.</p>
        <ParamEditor v-model="form.params" :allowed-locations="['local']" />
      </DetailSection>

      <DetailSection title="generated input schema">
        <InputSchemaPreview :params="form.params" />
      </DetailSection>

      <DetailSection title="output schema">
        <p class="mb-3 text-xs text-ink-dim">
          A JSON Schema (as YAML or JSON) the script's value must conform to at the end of a run — a mismatch fails the run
          (`output_schema_violation`). A schema with `"type": "object"` becomes the tool's MCP `outputSchema`. `{}` accepts any value.
        </p>
        <CodeEditor v-model="schemaText" lang="structured" :rows="6" label="output schema" />
      </DetailSection>

      <DetailSection title="own budget">
        <BudgetsEditor v-model="form.budgets" />
      </DetailSection>

      <div class="flex items-center gap-3">
        <button type="submit" :disabled="submitting" :class="primaryButtonClass">
          {{ submitting ? "saving…" : "save" }}
        </button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button>
        <RouterLink :to="mode === 'create' ? '/scripts' : `/scripts/${props.slug}`" :class="ghostButtonClass">cancel</RouterLink>
      </div>
    </form>
  </div>
</template>
