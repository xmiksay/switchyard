<script setup lang="ts">
// New/edit form for a skill (Fáze 7): its description, the SKILL.md body and its files (YAML or
// JSON of path → text). A space skill is a draft until approved.
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref } from "vue";
import { errorMessages } from "@/api";
import type { ScopeKind, SkillSpec } from "@/api";
import { useSkillsStore } from "@/stores/agents";
import { useSessionStore } from "@/stores/session";
import { slugError } from "@/lib/slug";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { fieldClass, primaryButtonClass } from "@/lib/formStyle";
import { formatStructured, parseJsonField } from "@/lib/structured";
import CodeEditor from "@/components/code/CodeEditor.vue";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("skill");
const store = useSkillsStore();
const session = useSessionStore();
const roles = session.me?.roles ?? [];
const scope = ref<ScopeKind>(roles.includes("editor") || roles.includes("admin") ? "space" : "personal");
const slugInput = ref(props.slug ?? "");
const form = ref<SkillSpec>({ description: "", body: "", files: {} });
const filesText = ref("{}");
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");
const submitting = ref(false);
const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));

onMounted(async () => {
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      form.value = { description: existing.description, body: existing.body, files: existing.files ?? {} };
      filesText.value = formatStructured(existing.files ?? {});
      scope.value = existing.scope;
    }
    loading.value = false;
  }
});

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply) && scope.value === "space");

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  const files = parseJsonField<Record<string, string>>("files", filesText.value, "object");
  if ("error" in files) {
    errors.value = [files.error];
    return;
  }
  form.value.files = files.value;
  submitting.value = true;
  errors.value = [];
  try {
    if (props.mode === "create") await store.create(slugInput.value, { ...form.value, scope: scope.value }, { apply });
    else if (props.slug) await store.update(props.slug, form.value, { apply });
    await finishTags(props.slug ?? slugInput.value, {
      created: props.mode === "create",
      done: "/skills",
      edit: `/skills/${props.slug ?? slugInput.value}/edit`,
    });
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading skill" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader :title="mode === 'create' ? 'New Skill' : `Edit ${props.slug}`" subtitle="skill — SKILL.md and its files" :back="{ to: '/skills', label: 'skills' }" />
    <ValidationErrors :errors="errors" />
    <form class="flex flex-col gap-6" @submit.prevent="submit(false)">
      <DetailSection title="identity">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="review-pr" />
          </FormField>
          <FormField v-if="mode === 'create'" label="scope">
            <select v-model="scope" class="max-w-48" :class="fieldClass">
              <option value="space">space</option>
              <option value="personal">personal</option>
            </select>
          </FormField>
          <FormField label="description (one line; the MCP prompt's description)" required>
            <input v-model="form.description" :class="fieldClass" />
          </FormField>
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>
      <DetailSection title="SKILL.md body">
        <CodeEditor v-model="form.body" lang="markdown" :rows="12" label="SKILL.md body" />
      </DetailSection>
      <DetailSection title="files (YAML or JSON: relative path → text)">
        <CodeEditor v-model="filesText" lang="structured" :rows="6" label="files" />
      </DetailSection>
      <div><button type="submit" :disabled="submitting" :class="primaryButtonClass">{{ submitting ? "saving…" : "save" }}</button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button></div>
    </form>
  </div>
</template>
