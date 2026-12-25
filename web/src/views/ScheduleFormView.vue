<script setup lang="ts">
// New/edit form for a schedule (roadmap Fáze 3): a five-field cron expression in an IANA zone
// (the browser's by default) with a preview of the next five due times, the script and its
// arguments (checked against the script's parameters on save, 422).
import { computed, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { ApiError, schedulesApi } from "@/api";
import type { ScopeKind } from "@/api";
import { useScriptsStore } from "@/stores/scripts";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ScopeSelect from "@/components/ScopeSelect.vue";
import { checkboxClass, fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import { formatDateTime } from "@/lib/format";
import { slugError } from "@/lib/slug";
import { browserZone, cronShapeProblem } from "@/lib/triggers";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const router = useRouter();
const scripts = useScriptsStore();

const slugInput = ref(props.slug ?? "");
const scope = ref<ScopeKind>("personal");
const description = ref("");
const script = ref("");
const args = ref("{}");
const cron = ref("0 9 * * 1-5");
const timezone = ref(browserZone());
const enabled = ref(false);
const preview = ref<string[]>([]);
const previewError = ref<string | null>(null);
const errors = ref<string[]>([]);
const submitting = ref(false);
const loading = ref(props.mode === "edit");

onMounted(async () => {
  await scripts.fetchList();
  if (props.mode === "edit" && props.slug) {
    try {
      const s = await schedulesApi.get(props.slug);
      scope.value = s.scope;
      description.value = s.description ?? "";
      script.value = s.script ?? "";
      args.value = JSON.stringify(s.args, null, 2);
      cron.value = s.cron;
      timezone.value = s.timezone;
      enabled.value = s.enabled;
      errors.value = s.problems;
    } catch (e) {
      errors.value = e instanceof ApiError ? e.messages : ["request failed"];
    }
    loading.value = false;
  }
});

const cronProblem = computed(() => cronShapeProblem(cron.value));
watch(
  [cron, timezone],
  async () => {
    if (cronProblem.value) return;
    try {
      preview.value = await schedulesApi.preview(cron.value, timezone.value);
      previewError.value = null;
    } catch (e) {
      preview.value = [];
      previewError.value = e instanceof ApiError ? e.message : "preview failed";
    }
  },
  { immediate: true },
);

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));
const targets = computed(() => scripts.items.filter((s) => scope.value === "personal" || s.scope === "space"));

async function submit(): Promise<void> {
  if (slugProblem.value || cronProblem.value) return;
  errors.value = [];
  let parsed: Record<string, unknown>;
  try {
    parsed = JSON.parse(args.value) as Record<string, unknown>;
  } catch {
    errors.value = ["the arguments are not valid JSON"];
    return;
  }
  submitting.value = true;
  const body = {
    description: description.value || null,
    script: script.value || null,
    args: parsed,
    cron: cron.value,
    timezone: timezone.value,
    enabled: enabled.value,
  };
  try {
    if (props.mode === "create") await schedulesApi.create({ ...body, slug: slugInput.value, scope: scope.value });
    else if (props.slug) await schedulesApi.update(props.slug, body);
    router.push(`/schedules/${props.slug ?? slugInput.value}`);
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading schedule" />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Schedule' : `Edit ${props.slug}`"
      subtitle="schedule — not versioned: a space schedule is changed by an admin, at once"
      :back="{ to: '/schedules', label: 'schedules' }"
    />
    <ValidationErrors :errors="errors" />
    <form class="flex flex-col gap-6" @submit.prevent="submit">
      <DetailSection title="schedule">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="nightly-sync" />
          </FormField>
          <FormField v-if="mode === 'create'" label="scope" required>
            <ScopeSelect v-model="scope" />
          </FormField>
          <FormField label="description">
            <input v-model="description" :class="fieldClass" />
          </FormField>
          <FormField label="cron" required help="minute hour day-of-month month day-of-week" :errors="cronProblem ? [cronProblem] : []">
            <input v-model="cron" :class="fieldClass + ' max-w-64 font-mono'" />
          </FormField>
          <FormField label="time zone" required help="IANA, e.g. Europe/Prague">
            <input v-model="timezone" :class="fieldClass + ' max-w-64 font-mono'" />
          </FormField>
          <div class="text-xs text-ink-dim">
            <span class="text-[11px] tracking-[0.1em] text-ink-faint uppercase">next due</span>
            <p v-if="previewError" class="text-error">{{ previewError }}</p>
            <ul v-else class="font-mono"><li v-for="t in preview" :key="t">{{ formatDateTime(t) }}</li></ul>
          </div>
          <FormField label="script">
            <select v-model="script" :class="fieldClass + ' max-w-80'">
              <option value="">— none —</option>
              <option v-for="s in targets" :key="s.slug" :value="s.slug">{{ s.slug }} ({{ s.scope }})</option>
            </select>
          </FormField>
          <FormField label="arguments" help="a JSON object, checked against the script's parameters">
            <textarea v-model="args" rows="4" :class="textareaClass + ' font-mono'" />
          </FormField>
          <label class="flex items-center gap-2 text-sm text-ink-dim">
            <input v-model="enabled" type="checkbox" :class="checkboxClass" /> enabled
          </label>
        </div>
      </DetailSection>
      <div class="flex gap-3">
        <button type="submit" :class="primaryButtonClass" :disabled="submitting || !!slugProblem || !!cronProblem">save</button>
        <RouterLink :to="props.slug ? `/schedules/${props.slug}` : '/schedules'" :class="ghostButtonClass">cancel</RouterLink>
      </div>
    </form>
  </div>
</template>
