<script setup lang="ts">
// "Load a preset": the hook presets of every built-in plugin (Fáze 5), no install needed. Picking
// one replaces the form's `verify` with a copy of the preset.
import { onMounted, ref } from "vue";
import { pluginsApi, type PluginPreset, type Verify } from "@/api";
import { fieldClass } from "@/lib/formStyle";
import { fromPreset } from "@/lib/plugins";

const emit = defineEmits<{ pick: [verify: Verify] }>();
const presets = ref<PluginPreset[]>([]);

onMounted(async () => {
  try {
    presets.value = await pluginsApi.presets();
  } catch {
    // The presets are a convenience; the form works without them.
  }
});

function pick(event: Event): void {
  const index = Number((event.target as HTMLSelectElement).value);
  const preset = presets.value[index];
  if (preset) emit("pick", fromPreset(preset.verify));
  (event.target as HTMLSelectElement).value = "";
}
</script>

<template>
  <select v-if="presets.length > 0" :class="fieldClass + ' max-w-80'" value="" @change="pick">
    <option value="">load a preset from a plugin…</option>
    <option v-for="(p, i) in presets" :key="`${p.plugin}/${p.name}`" :value="i">{{ p.plugin }} — {{ p.name }}</option>
  </select>
</template>
