<script setup lang="ts">
// New/edit form for a `PackCommand` (Fáze 4). Commands live in the space only: a save is a draft
// that runs nowhere until it is approved — approving it means letting this program run on the
// server, so it shows up with a "process on the server" label on the approval screen.
import { computed, onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { ApiError } from "@/api";
import type { PackCommand } from "@/api";
import { useCommandsStore } from "@/stores/commands";
import { useInstancesStore } from "@/stores/instances";
import { argvProblems, asPackParams } from "@/lib/commandArgv";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import StringListEditor from "@/components/form/StringListEditor.vue";
import KeyValueEditor from "@/components/form/KeyValueEditor.vue";
import CommandParamEditor from "@/components/form/CommandParamEditor.vue";
import InputSchemaPreview from "@/components/form/InputSchemaPreview.vue";
import { fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const router = useRouter();
const store = useCommandsStore();
const instances = useInstancesStore();

function blank(): PackCommand {
  return { argv: ["/usr/bin/"], params: [], env: {}, env_from: {}, max_duration_ms: 30000, queue_ttl_ms: 60000, max_output_bytes: 65536 };
}

const slugInput = ref(props.slug ?? "");
const form = ref<PackCommand>(blank());
const submitting = ref(false);
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");
// env_from takes a space instance with an application credential (`token` or `app`).
const credentialed = computed(() => instances.items.filter((i) => i.scope === "space" && i.authorization));
const problems = computed(() => argvProblems(form.value.argv, form.value.params));
const env = computed({
  get: () => form.value.env ?? {},
  set: (v: Record<string, string>) => (form.value.env = v),
});
const envFrom = computed({
  get: () => form.value.env_from ?? {},
  set: (v: Record<string, string>) => (form.value.env_from = v),
});
const seconds = (key: "max_duration_ms" | "queue_ttl_ms") =>
  computed({
    get: () => form.value[key] / 1000,
    set: (v: number) => (form.value[key] = Math.round(v * 1000)),
  });
const maxDuration = seconds("max_duration_ms");
const queueTtl = seconds("queue_ttl_ms");

onMounted(async () => {
  await instances.fetchList();
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) form.value = { ...existing };
    loading.value = false;
  }
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));

async function submit(): Promise<void> {
  if (slugProblem.value) return;
  submitting.value = true;
  errors.value = [];
  try {
    if (props.mode === "create") {
      await store.create(slugInput.value, { ...form.value, scope: "space" });
      router.push(`/commands/${slugInput.value}`);
    } else if (props.slug) {
      await store.update(props.slug, form.value);
      router.push(`/commands/${props.slug}`);
    }
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading command" />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Command' : `Edit ${props.slug}`"
      subtitle="command — a space draft; it runs on the server only once approved"
      :back="{ to: mode === 'create' ? '/commands' : `/commands/${props.slug}`, label: mode === 'create' ? 'commands' : props.slug! }"
    />

    <ValidationErrors :errors="errors" />

    <form class="flex flex-col gap-6" @submit.prevent="submit">
      <DetailSection title="identity">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="dig" />
          </FormField>
          <p v-else class="font-mono text-sm text-ink">{{ props.slug }}</p>
          <FormField label="description">
            <textarea v-model="form.description" rows="2" :class="textareaClass" />
          </FormField>
        </div>
      </DetailSection>

      <DetailSection title="argv (no shell)">
        <p class="mb-3 text-xs text-ink-dim">
          The first element is the program's absolute path (no PATH lookup). Every other element is literal text or text
          with <code>{param}</code> — a value fills only its own element and is never split; a string_array param must be
          a whole element. An element naming an optional param without a value is left out (<code>--limit={n}</code>).
        </p>
        <StringListEditor v-model="form.argv" mono placeholder="{param} or literal" />
        <ul v-if="problems.length" class="mt-2 flex flex-col gap-0.5 text-xs text-error">
          <li v-for="p in problems" :key="p">{{ p }}</li>
        </ul>
      </DetailSection>

      <DetailSection title="parameters">
        <CommandParamEditor v-model="form.params" />
      </DetailSection>

      <DetailSection title="generated input schema">
        <InputSchemaPreview :params="asPackParams(form.params)" />
      </DetailSection>

      <DetailSection title="environment">
        <p class="mb-3 text-xs text-ink-dim">
          The process starts with an empty environment (only PATH, HOME, TMPDIR, LANG). Static values are not secrets —
          they are versioned and shown in every diff.
        </p>
        <KeyValueEditor v-model="env" />
        <p class="mt-4 mb-2 text-xs text-ink-dim">
          env_from — a variable filled with the raw credential of a space instance (a <code>token</code> or
          <code>app</code> authorization); masked as *** in all output. Credentialed instances:
          <span class="font-mono">{{ credentialed.map((i) => i.slug).join(", ") || "none" }}</span>
        </p>
        <KeyValueEditor v-model="envFrom" />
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
        <RouterLink :to="mode === 'create' ? '/commands' : `/commands/${props.slug}`" :class="ghostButtonClass">cancel</RouterLink>
      </div>
    </form>
  </div>
</template>
