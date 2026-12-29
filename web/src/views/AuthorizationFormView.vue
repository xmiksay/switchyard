<script setup lang="ts">
// New/edit form for an authorization. `delegated` always runs over the built-in `login` app on
// the caller's own token; `app` uses an external app's client credentials; `token` stores a
// sealed value that is never shown again (a blank field keeps the stored one).
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref } from "vue";
import { useSessionStore } from "@/stores/session";
import { useRouter } from "vue-router";
import { errorMessages } from "@/api";
import type { AuthorizationWrite, ScopeKind } from "@/api";
import { authorizationsApi } from "@/api";
import { useAuthorizationsStore } from "@/stores/authorizations";
import { useExternalAppsStore } from "@/stores/externalApps";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ScopeSelect from "@/components/ScopeSelect.vue";
import { dangerButtonClass, fieldClass, ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";
import { invalidateLists } from "@/lib/freshness";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const session = useSessionStore();
const router = useRouter();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("authorization");
const store = useAuthorizationsStore();
const apps = useExternalAppsStore();

const slugInput = ref(props.slug ?? "");
const scope = ref<ScopeKind>("personal");
const form = ref<AuthorizationWrite>({
  kind: "token",
  flow: null,
  app: null,
  header_name: "Authorization",
  value_template: "Bearer {token}",
  placement: "header",
  expires_at: null,
});
const credential = ref("");
const hasCredential = ref(false);
const status = ref<string | null>(null);
const submitting = ref(false);
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");

onMounted(async () => {
  await apps.fetchList();
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      form.value = { ...existing, app: existing.kind === "app" ? existing.app : null };
      scope.value = existing.scope;
      hasCredential.value = existing.has_credential;
      status.value = existing.status;
    }
    loading.value = false;
  }
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));
const usableApps = computed(() => apps.items.filter((a) => a.scope === scope.value));

function payload(): AuthorizationWrite {
  const f = form.value;
  return {
    kind: f.kind,
    flow: f.kind === "delegated" ? (f.flow ?? "obo") : f.kind === "app" ? "client_credentials" : null,
    app: f.kind === "app" ? f.app : null,
    header_name: f.header_name,
    value_template: f.value_template,
    placement: f.kind === "token" ? (f.placement ?? "header") : "header",
    expires_at: f.expires_at || null,
    credential: f.kind === "token" && credential.value ? credential.value : undefined,
  };
}

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply) && scope.value === "space");

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  submitting.value = true;
  errors.value = [];
  try {
    if (props.mode === "create") await store.create(slugInput.value, { ...payload(), scope: scope.value }, { apply });
    else if (props.slug) await store.update(props.slug, payload(), { apply });
    await finishTags(props.slug ?? slugInput.value, {
      created: props.mode === "create",
      done: "/authorizations",
      edit: `/authorizations/${props.slug ?? slugInput.value}/edit`,
    });
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    submitting.value = false;
  }
}

async function act(action: "revoke" | "remove"): Promise<void> {
  if (!props.slug) return;
  errors.value = [];
  try {
    if (action === "revoke") {
      await authorizationsApi.revoke(props.slug);
      invalidateLists();
    } else await store.remove(props.slug);
    router.push("/authorizations");
  } catch (e) {
    errors.value = errorMessages(e);
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading authorization" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Authorization' : `Edit ${props.slug}`"
      :subtitle="status ? `authorization — ${status}` : 'authorization'"
      :back="{ to: '/authorizations', label: 'authorizations' }"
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
          <FormField label="kind" required>
            <select v-model="form.kind" :class="fieldClass + ' max-w-64'">
              <option value="delegated">delegated — on behalf of the caller</option>
              <option value="app" :disabled="scope !== 'space'">app — client credentials (space only)</option>
              <option value="token">token — a stored value</option>
            </select>
          </FormField>
          <FormField v-if="form.kind === 'delegated'" label="flow" required help="Runs on the caller's own login-IdP token via the built-in login app. Never falls back to an app identity.">
            <select v-model="form.flow" :class="fieldClass + ' max-w-64'">
              <option value="obo">on-behalf-of (Entra)</option>
              <option value="token_exchange">token exchange (RFC 8693)</option>
            </select>
          </FormField>
          <FormField v-if="form.kind === 'app'" label="external app" required>
            <select v-model="form.app" :class="fieldClass + ' max-w-64'">
              <option v-for="a in usableApps" :key="a.slug" :value="a.slug">{{ a.slug }}</option>
            </select>
          </FormField>
          <FormField
            v-if="form.kind === 'token'"
            label="token"
            :help="hasCredential ? 'A value is stored. Leave blank to keep it; it is never shown again.' : 'Sealed in the database and never shown again.'"
          >
            <input v-model="credential" type="password" autocomplete="new-password" :class="fieldClass + ' font-mono'" :placeholder="hasCredential ? 'unchanged' : ''" />
          </FormField>
          <FormField label="expires at" help="ISO 8601; empty for none. An expired authorization is refused at call time.">
            <input v-model="form.expires_at" :class="fieldClass + ' max-w-64 font-mono'" placeholder="2027-01-01T00:00:00Z" />
          </FormField>
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>
      <DetailSection title="placement">
        <div class="flex flex-col gap-4">
          <FormField
            v-if="form.kind === 'token'"
            label="where the token goes"
            help="A path prefix (/bot{token}, Telegram) is added only to the URL actually sent: runs, logs and errors never record it."
          >
            <select v-model="form.placement" :class="fieldClass + ' max-w-64'">
              <option value="header">a header</option>
              <option value="path_prefix">a path prefix</option>
            </select>
          </FormField>
          <FormField v-if="form.kind !== 'token' || form.placement !== 'path_prefix'" label="header name" required>
            <input v-model="form.header_name" :class="fieldClass + ' font-mono'" />
          </FormField>
          <FormField
            label="value template"
            required
            :help="form.placement === 'path_prefix' && form.kind === 'token' ? 'Starts with /, holds {token} once: /bot{token}.' : '{token} is replaced by the token.'"
          >
            <input v-model="form.value_template" :class="fieldClass + ' font-mono'" />
          </FormField>
        </div>
      </DetailSection>
      <div class="flex items-center gap-3">
        <button type="submit" :disabled="submitting" :class="primaryButtonClass">{{ submitting ? "saving…" : "save" }}</button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button>
        <RouterLink to="/authorizations" :class="ghostButtonClass">cancel</RouterLink>
        <button v-if="mode === 'edit' && status !== 'revoked'" type="button" :class="dangerButtonClass" @click="act('revoke')">revoke</button>
        <button v-if="mode === 'edit'" type="button" :class="dangerButtonClass" @click="act('remove')">delete</button>
      </div>
    </form>
  </div>
</template>
