<script setup lang="ts">
// New/edit form for an instance. A personal instance may run over a space service but only uses
// one of its owner's own authorizations; the server enforces that (`authz::scope_rules`).
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref } from "vue";
import { useSessionStore } from "@/stores/session";
import { useRouter } from "vue-router";
import { errorMessages } from "@/api";
import type { InstanceDef, ScopeKind } from "@/api";
import { useInstancesStore } from "@/stores/instances";
import { useServicesStore } from "@/stores/services";
import { useAuthorizationsStore } from "@/stores/authorizations";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import StringListEditor from "@/components/form/StringListEditor.vue";
import ScopeSelect from "@/components/ScopeSelect.vue";
import { dangerButtonClass, fieldClass, ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";
import { toInstanceBody } from "@/lib/instances";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const session = useSessionStore();
const router = useRouter();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("instance");
const store = useInstancesStore();
const services = useServicesStore();
const authorizations = useAuthorizationsStore();

const slugInput = ref(props.slug ?? "");
const scope = ref<ScopeKind>("personal");
const broken = ref(false);
const form = ref<InstanceDef>({ service: "", authorization: null, scopes: [], audience: null });
const submitting = ref(false);
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");

onMounted(async () => {
  await Promise.all([services.fetchList(), authorizations.fetchList()]);
  if (props.mode === "create") form.value.service = services.items[0]?.slug ?? "";
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      form.value = toInstanceBody(existing);
      broken.value = existing.broken;
      scope.value = existing.scope;
    }
    loading.value = false;
  }
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));
// Only authorizations of the instance's own scope are usable; the server is the authority.
const usableAuthorizations = computed(() => authorizations.items.filter((a) => a.scope === scope.value));
const service = computed(() => services.items.find((s) => s.slug === form.value.service) ?? null);
const serviceOrigin = computed(() => {
  try {
    return service.value ? new URL(service.value.base_url).origin : "https://api.example.com";
  } catch {
    return "https://api.example.com";
  }
});
const delegated = computed(
  () => authorizations.items.find((a) => a.slug === form.value.authorization)?.kind === "delegated",
);

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply) && scope.value === "space");

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  submitting.value = true;
  errors.value = [];
  const payload = toInstanceBody(form.value);
  try {
    if (props.mode === "create") {
      await store.create(slugInput.value, { ...payload, scope: scope.value }, { apply });
    } else if (props.slug) {
      await store.update(props.slug, payload, { apply });
    }
    await finishTags(props.slug ?? slugInput.value, {
      created: props.mode === "create",
      done: "/instances",
      edit: `/instances/${props.slug ?? slugInput.value}/edit`,
    });
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    submitting.value = false;
  }
}

async function remove(): Promise<void> {
  if (!props.slug) return;
  errors.value = [];
  try {
    await store.remove(props.slug);
    router.push("/instances");
  } catch (e) {
    errors.value = errorMessages(e);
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading instance" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Instance' : `Edit ${props.slug}`"
      subtitle="instance — service + authorization, human-only writes (I5)"
      :back="{ to: '/instances', label: 'instances' }"
    />
    <ValidationErrors :errors="errors" />
    <form class="flex flex-col gap-6" @submit.prevent="submit(false)">
      <DetailSection title="identity">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="crm-obo" />
          </FormField>
          <p v-else class="font-mono text-sm text-ink">{{ props.slug }}</p>
          <FormField v-if="mode === 'create'" label="scope" required>
            <ScopeSelect v-model="scope" />
          </FormField>
          <FormField label="service" required>
            <p v-if="broken" class="text-sm text-error">
              Its service was deleted, so every call fails with <code>service_deleted</code>. Pick a service to repair it, or delete it.
            </p>
            <select v-model="form.service" :class="fieldClass + ' max-w-64'">
              <option v-for="s in services.items" :key="s.slug" :value="s.slug">{{ s.slug }} ({{ s.scope }})</option>
            </select>
          </FormField>
          <FormField label="authorization" help="none: the instance sends no credential. A personal instance uses only your own authorizations.">
            <select v-model="form.authorization" :class="fieldClass + ' max-w-64'">
              <option :value="null">none</option>
              <option v-for="a in usableAuthorizations" :key="a.slug" :value="a.slug">{{ a.slug }} ({{ a.kind }})</option>
            </select>
          </FormField>
          <FormField label="bound origin" help="Must be the service's own origin (I5); blank uses it.">
            <input v-model="form.bound_origin" :class="fieldClass + ' font-mono'" :placeholder="serviceOrigin" />
          </FormField>
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>
      <DetailSection title="token request">
        <div class="flex flex-col gap-4">
          <FormField label="scopes" help="Requested for a minted token (OBO, token exchange, client credentials), e.g. api://crm/.default.">
            <StringListEditor v-model="form.scopes" placeholder="api://crm/.default" />
          </FormField>
          <FormField v-if="delegated" label="audience" help="RFC 8693 audience (token exchange only).">
            <input v-model="form.audience" :class="fieldClass + ' font-mono'" />
          </FormField>
        </div>
      </DetailSection>
      <div class="flex items-center gap-3">
        <button type="submit" :disabled="submitting" :class="primaryButtonClass">{{ submitting ? "saving…" : "save" }}</button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button>
        <RouterLink to="/instances" :class="ghostButtonClass">cancel</RouterLink>
        <button v-if="mode === 'edit'" type="button" :class="dangerButtonClass" @click="remove">delete</button>
      </div>
    </form>
  </div>
</template>
