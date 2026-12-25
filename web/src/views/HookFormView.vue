<script setup lang="ts">
// New/edit form for a hook (roadmap Fáze 3). The secret is write-only (blank keeps the stored
// one); enabling needs one, and a hook that does not pass the static check (its script reaches a
// delegated instance, needs arguments, …) is refused with every problem (422).
import { computed, onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { ApiError, hooksApi } from "@/api";
import type { HookLimits, ScopeKind, Verify } from "@/api";
import { useScriptsStore } from "@/stores/scripts";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ScopeSelect from "@/components/ScopeSelect.vue";
import VerifyEditor from "@/components/triggers/VerifyEditor.vue";
import PresetPicker from "@/components/plugins/PresetPicker.vue";
import { checkboxClass, fieldClass, ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";
import { defaultVerify, verifyProblems } from "@/lib/triggers";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const router = useRouter();
const scripts = useScriptsStore();

const slugInput = ref(props.slug ?? "");
const scope = ref<ScopeKind>("personal");
const description = ref("");
const script = ref<string>("");
const verify = ref<Verify>(defaultVerify("hmac"));
const limits = ref<HookLimits>({ max_payload_bytes: 1048576, max_concurrent: 4, max_pending: 100, max_attempts: 3 });
const enabled = ref(false);
const secret = ref("");
const hasSecret = ref(false);
const errors = ref<string[]>([]);
const submitting = ref(false);
const loading = ref(props.mode === "edit");

onMounted(async () => {
  await scripts.fetchList();
  if (props.mode === "edit" && props.slug) {
    try {
      const h = await hooksApi.get(props.slug);
      scope.value = h.scope;
      description.value = h.description ?? "";
      script.value = h.script ?? "";
      verify.value = h.verify;
      limits.value = h.limits;
      enabled.value = h.enabled;
      hasSecret.value = h.has_secret;
      errors.value = h.problems;
    } catch (e) {
      errors.value = e instanceof ApiError ? e.messages : ["request failed"];
    }
    loading.value = false;
  }
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));
// A space hook starts a space script; a personal one its owner's or a space script.
const targets = computed(() => scripts.items.filter((s) => scope.value === "personal" || s.scope === "space"));
const blocked = computed(() => !!slugProblem.value || verifyProblems(verify.value).length > 0);

async function submit(): Promise<void> {
  if (blocked.value) return;
  submitting.value = true;
  errors.value = [];
  const body = {
    description: description.value || null,
    script: script.value || null,
    verify: verify.value,
    limits: limits.value,
    enabled: enabled.value,
    secret: secret.value || undefined,
  };
  try {
    if (props.mode === "create") await hooksApi.create({ ...body, slug: slugInput.value, scope: scope.value });
    else if (props.slug) await hooksApi.update(props.slug, body);
    router.push(`/hooks/${props.slug ?? slugInput.value}`);
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading hook" />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Hook' : `Edit ${props.slug}`"
      subtitle="hook — not versioned: a space hook is changed by an admin, at once"
      :back="{ to: '/hooks', label: 'hooks' }"
    />
    <ValidationErrors :errors="errors" />
    <form class="flex flex-col gap-6" @submit.prevent="submit">
      <DetailSection title="hook">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="github-push" />
          </FormField>
          <FormField v-if="mode === 'create'" label="scope" required>
            <ScopeSelect v-model="scope" />
          </FormField>
          <FormField label="description">
            <input v-model="description" :class="fieldClass" />
          </FormField>
          <FormField label="script" help="the approved script each delivery starts; it reads the delivery as event()">
            <select v-model="script" :class="fieldClass + ' max-w-80'">
              <option value="">— none —</option>
              <option v-for="s in targets" :key="s.slug" :value="s.slug">{{ s.slug }} ({{ s.scope }})</option>
            </select>
          </FormField>
          <FormField label="secret" :help="hasSecret ? 'A secret is stored. Leave blank to keep it; it is never shown again.' : 'Sealed in the database and never shown again. Needed to enable the hook.'">
            <input v-model="secret" type="password" autocomplete="new-password" :class="fieldClass + ' max-w-80 font-mono'" :placeholder="hasSecret ? 'unchanged' : ''" />
          </FormField>
          <label class="flex items-center gap-2 text-sm text-ink-dim">
            <input v-model="enabled" type="checkbox" :class="checkboxClass" /> enabled
          </label>
        </div>
      </DetailSection>
      <DetailSection title="verification">
        <div class="mb-4"><PresetPicker @pick="(v) => (verify = v)" /></div>
        <VerifyEditor v-model="verify" />
      </DetailSection>
      <DetailSection title="limits">
        <div class="flex flex-wrap gap-4">
          <FormField label="max payload (bytes)">
            <input v-model.number="limits.max_payload_bytes" type="number" min="1" :class="fieldClass + ' max-w-36'" />
          </FormField>
          <FormField label="runs at once" help="1–64">
            <input v-model.number="limits.max_concurrent" type="number" min="1" max="64" :class="fieldClass + ' max-w-24'" />
          </FormField>
          <FormField label="max pending" help="over it: 503 + Retry-After">
            <input v-model.number="limits.max_pending" type="number" min="1" max="10000" :class="fieldClass + ' max-w-28'" />
          </FormField>
          <FormField label="attempts" help="retried only before the first write (1–5)">
            <input v-model.number="limits.max_attempts" type="number" min="1" max="5" :class="fieldClass + ' max-w-24'" />
          </FormField>
        </div>
      </DetailSection>
      <div class="flex gap-3">
        <button type="submit" :class="primaryButtonClass" :disabled="submitting || blocked">save</button>
        <RouterLink :to="props.slug ? `/hooks/${props.slug}` : '/hooks'" :class="ghostButtonClass">cancel</RouterLink>
      </div>
    </form>
  </div>
</template>
