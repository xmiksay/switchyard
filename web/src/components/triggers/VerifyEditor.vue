<script setup lang="ts">
// The `verify` document of a hook (T3): the core preset (`hmac`, optionally with a signed
// timestamp, or `token`), where the delivery id and event type come from, and the extra headers
// kept. Shows what the sender signs and warns about what the server would refuse.
import { computed } from "vue";
import type { HmacVerify, TimestampSpec, Verify } from "@/api";
import FormField from "@/components/form/FormField.vue";
import StringListEditor from "@/components/form/StringListEditor.vue";
import { checkboxClass, fieldClass } from "@/lib/formStyle";
import { defaultVerify, signedPreview, verifyProblems } from "@/lib/triggers";

const model = defineModel<Verify>({ required: true });

const problems = computed(() => verifyProblems(model.value));
const preview = computed(() => signedPreview(model.value));
const hmac = computed(() => (model.value.preset === "hmac" ? (model.value as HmacVerify) : null));

function setPreset(preset: Verify["preset"]): void {
  if (preset !== model.value.preset) model.value = defaultVerify(preset);
}

function toggleTimestamp(on: boolean): void {
  if (!hmac.value) return;
  const timestamp: TimestampSpec | null = on
    ? { header: "x-slack-request-timestamp", window_secs: 300, signed: "v0:{timestamp}:{body}" }
    : null;
  model.value = { ...hmac.value, timestamp };
}

const keptHeaders = computed({
  get: () => model.value.headers,
  set: (headers: string[]) => (model.value = { ...model.value, headers }),
});
</script>

<template>
  <div class="flex flex-col gap-4">
    <FormField label="preset" required>
      <select :value="model.preset" :class="fieldClass + ' max-w-64'" @change="setPreset(($event.target as HTMLSelectElement).value as Verify['preset'])">
        <option value="hmac">hmac — a signature over the raw body</option>
        <option value="token">token — a shared token in a header</option>
      </select>
    </FormField>
    <FormField :label="model.preset === 'hmac' ? 'signature header' : 'token header'" required>
      <input v-model="model.header" :class="fieldClass + ' max-w-80 font-mono'" />
    </FormField>
    <template v-if="hmac">
      <div class="flex gap-4">
        <FormField label="algorithm">
          <select v-model="hmac.algorithm" :class="fieldClass + ' max-w-40'">
            <option value="sha256">sha256</option>
            <option value="sha512">sha512</option>
          </select>
        </FormField>
        <FormField label="encoding">
          <select v-model="hmac.encoding" :class="fieldClass + ' max-w-40'">
            <option value="hex">hex</option>
            <option value="base64">base64</option>
          </select>
        </FormField>
        <FormField label="prefix" help="stripped before decoding, e.g. sha256=">
          <input v-model="hmac.prefix" :class="fieldClass + ' max-w-40 font-mono'" />
        </FormField>
      </div>
      <label class="flex items-center gap-2 text-sm text-ink-dim">
        <input type="checkbox" :class="checkboxClass" :checked="!!hmac.timestamp" @change="toggleTimestamp(($event.target as HTMLInputElement).checked)" />
        signed timestamp (refuses old and replayed deliveries)
      </label>
      <div v-if="hmac.timestamp" class="flex flex-wrap gap-4">
        <FormField label="timestamp header">
          <input v-model="hmac.timestamp.header" :class="fieldClass + ' max-w-64 font-mono'" />
        </FormField>
        <FormField label="window (s)" help="1–3600, either way">
          <input v-model.number="hmac.timestamp.window_secs" type="number" min="1" max="3600" :class="fieldClass + ' max-w-28'" />
        </FormField>
        <FormField label="signed string" help="{timestamp} and {body} only">
          <input v-model="hmac.timestamp.signed" :class="fieldClass + ' max-w-64 font-mono'" />
        </FormField>
      </div>
    </template>
    <FormField v-else label="prefix" help="stripped before comparing, e.g. Bearer">
      <input v-model="model.prefix" :class="fieldClass + ' max-w-40 font-mono'" />
    </FormField>
    <p class="font-mono text-xs text-ink-dim">{{ preview }}</p>
    <div class="flex flex-wrap gap-4">
      <FormField label="delivery id header" help="else sha256 of the body">
        <input v-model="model.delivery_header" :class="fieldClass + ' max-w-64 font-mono'" />
      </FormField>
      <FormField label="event type header">
        <input v-model="model.type_header" :class="fieldClass + ' max-w-64 font-mono'" />
      </FormField>
      <FormField label="event type pointer" help="JSON pointer into the body, e.g. /type">
        <input v-model="model.type_pointer" :class="fieldClass + ' max-w-48 font-mono'" />
      </FormField>
    </div>
    <FormField label="kept headers" help="shown to the script as event().headers; never the signature or token header">
      <StringListEditor v-model="keptHeaders" placeholder="user-agent" mono />
    </FormField>
    <p v-for="p in problems" :key="p" class="text-xs text-error">{{ p }}</p>
  </div>
</template>
