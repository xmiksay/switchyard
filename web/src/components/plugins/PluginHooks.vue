<script setup lang="ts">
// A plugin's hooks (not versioned: an admin changes them at once, through the ordinary hooks
// API). Each arrives disabled, without a target and without a secret: copy its URL into the
// sender, set or generate the secret, pick the approved space script that handles it, enable it.
import { computed, onMounted, ref } from "vue";
import { ApiError, hooksApi, type PluginHookView } from "@/api";
import { useScriptsStore } from "@/stores/scripts";
import StatusPill from "@/components/StatusPill.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { useClipboard } from "@/composables/useClipboard";
import { fieldClass, ghostButtonClass } from "@/lib/formStyle";
import { generateSecret } from "@/lib/plugins";

defineProps<{ hooks: PluginHookView[]; manage: boolean }>();
const emit = defineEmits<{ changed: [] }>();
const scripts = useScriptsStore();
const { copy, copied } = useClipboard();
const secrets = ref<Record<string, string>>({});
const errors = ref<string[]>([]);

onMounted(() => scripts.fetchList());
const targets = computed(() => scripts.items.filter((s) => s.scope === "space"));

async function save(h: PluginHookView, change: { script?: string | null; enabled?: boolean }): Promise<void> {
  errors.value = [];
  try {
    const current = await hooksApi.get(h.slug);
    const secret = secrets.value[h.slug];
    await hooksApi.update(h.slug, {
      description: current.description,
      script: change.script !== undefined ? change.script : current.script,
      verify: current.verify,
      limits: current.limits,
      enabled: change.enabled ?? current.enabled,
      secret: secret || undefined,
    });
    secrets.value[h.slug] = "";
    emit("changed");
  } catch (e) {
    errors.value = e instanceof ApiError ? e.messages : ["request failed"];
  }
}
</script>

<template>
  <ValidationErrors :errors="errors" />
  <ul class="flex flex-col gap-4">
    <li v-for="h in hooks" :key="h.slug" class="flex flex-col gap-2 text-sm">
      <div class="flex flex-wrap items-center gap-3">
        <RouterLink :to="`/hooks/${h.slug}`" class="font-medium text-read hover:underline">{{ h.slug }}</RouterLink>
        <StatusPill :label="h.enabled ? 'enabled' : 'disabled'" :tone="h.enabled ? 'ok' : 'neutral'" />
        <StatusPill :label="h.has_secret ? 'secret set' : 'no secret'" :tone="h.has_secret ? 'ok' : 'partial'" />
        <code class="text-xs text-ink-dim">{{ h.url }}</code>
        <button type="button" :class="ghostButtonClass" @click="copy(h.url)">{{ copied ? "copied" : "copy url" }}</button>
      </div>
      <div v-if="manage" class="flex flex-wrap items-center gap-3">
        <input
          v-model="secrets[h.slug]"
          type="password"
          autocomplete="new-password"
          :class="fieldClass + ' max-w-72 font-mono'"
          :placeholder="h.has_secret ? 'secret: unchanged' : 'secret'"
        />
        <button type="button" :class="ghostButtonClass" @click="secrets[h.slug] = generateSecret()">generate</button>
        <button v-if="secrets[h.slug]" type="button" :class="ghostButtonClass" @click="copy(secrets[h.slug] ?? '')">copy secret</button>
        <button type="button" :class="ghostButtonClass" :disabled="!secrets[h.slug]" @click="save(h, {})">set secret</button>
        <select
          :value="h.script ?? ''"
          :class="fieldClass + ' max-w-64'"
          @change="save(h, { script: ($event.target as HTMLSelectElement).value || null })"
        >
          <option value="">— target script —</option>
          <option v-for="s in targets" :key="s.slug" :value="s.slug">{{ s.slug }}</option>
        </select>
        <button type="button" :class="ghostButtonClass" @click="save(h, { enabled: !h.enabled })">
          {{ h.enabled ? "disable" : "enable" }}
        </button>
      </div>
      <p v-if="manage && secrets[h.slug]" class="text-xs text-partial">
        Copy the secret into the sender before saving: it is never shown again.
      </p>
    </li>
  </ul>
</template>
