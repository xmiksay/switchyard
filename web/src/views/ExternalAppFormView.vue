<script setup lang="ts">
// New/edit form for an external app. External apps are space-only (Fáze H) and an admin's; the
// client secret is write-only (a blank field keeps the stored one).
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref } from "vue";
import { useSessionStore } from "@/stores/session";
import { useRouter } from "vue-router";
import { errorMessages } from "@/api";
import type { ExternalAppWrite } from "@/api";
import { useExternalAppsStore } from "@/stores/externalApps";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { dangerButtonClass, fieldClass, ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const session = useSessionStore();
const router = useRouter();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("external_app");
const store = useExternalAppsStore();

const slugInput = ref(props.slug ?? "");
const form = ref<ExternalAppWrite>({ issuer: "", client_id: "", client_auth: "secret" });
const secret = ref("");
const hasSecret = ref(false);
const submitting = ref(false);
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");

onMounted(async () => {
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      form.value = { issuer: existing.issuer, client_id: existing.client_id, client_auth: existing.client_auth };
      hasSecret.value = existing.has_client_secret;
    }
    loading.value = false;
  }
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply));

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  submitting.value = true;
  errors.value = [];
  const payload: ExternalAppWrite = { ...form.value, client_secret: secret.value || undefined };
  try {
    if (props.mode === "create") await store.create(slugInput.value, { ...payload, scope: "space" }, { apply });
    else if (props.slug) await store.update(props.slug, payload, { apply });
    await finishTags(props.slug ?? slugInput.value, {
      created: props.mode === "create",
      done: "/external-apps",
      edit: `/external-apps/${props.slug ?? slugInput.value}/edit`,
    });
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    submitting.value = false;
  }
}

async function remove(): Promise<void> {
  if (!props.slug) return;
  try {
    await store.remove(props.slug);
    router.push("/external-apps");
  } catch (e) {
    errors.value = errorMessages(e);
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading external app" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New External App' : `Edit ${props.slug}`"
      subtitle="external app (OIDC client)"
      :back="{ to: '/external-apps', label: 'external apps' }"
    />
    <ValidationErrors :errors="errors" />
    <form class="flex flex-col gap-6" @submit.prevent="submit(false)">
      <DetailSection title="client">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="crm-app" />
          </FormField>
          <p v-else class="font-mono text-sm text-ink">{{ props.slug }}</p>
          <FormField label="issuer" required help="Its discovery document names the token endpoint.">
            <input v-model="form.issuer" :class="fieldClass + ' font-mono'" placeholder="https://login.example.com/tenant/v2.0" />
          </FormField>
          <FormField label="client id" required>
            <input v-model="form.client_id" :class="fieldClass + ' font-mono'" />
          </FormField>
          <FormField label="client authentication" required>
            <select v-model="form.client_auth" :class="fieldClass + ' max-w-64'">
              <option value="secret">client secret</option>
              <option value="federated" >federated (workload identity)</option>
            </select>
          </FormField>
          <FormField v-if="form.client_auth === 'secret'" label="client secret" :help="hasSecret ? 'A secret is stored. Leave blank to keep it.' : 'Sealed in the database and never shown again.'">
            <input v-model="secret" type="password" autocomplete="new-password" :class="fieldClass + ' font-mono'" :placeholder="hasSecret ? 'unchanged' : ''" />
          </FormField>
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>
      <div class="flex items-center gap-3">
        <button type="submit" :disabled="submitting" :class="primaryButtonClass">{{ submitting ? "saving…" : "save" }}</button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button>
        <RouterLink to="/external-apps" :class="ghostButtonClass">cancel</RouterLink>
        <button v-if="mode === 'edit'" type="button" :class="dangerButtonClass" @click="remove">delete</button>
      </div>
    </form>
  </div>
</template>
