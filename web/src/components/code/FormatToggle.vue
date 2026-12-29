<script setup lang="ts">
// The remembered YAML/JSON switch of every structured-data view (useDataFormat).
import { useDataFormat } from "@/composables/useDataFormat";

const { format, setFormat } = useDataFormat();
const tabClass = (on: boolean) =>
  `text-[10px] tracking-[0.15em] uppercase ${on ? "text-read" : "text-ink-faint hover:text-ink-dim"}`;
</script>

<template>
  <div class="flex gap-2" role="group" aria-label="format">
    <button type="button" :class="tabClass(format === 'yaml')" :aria-pressed="format === 'yaml'" @click="setFormat('yaml')">yaml</button>
    <button type="button" :class="tabClass(format === 'json')" :aria-pressed="format === 'json'" @click="setFormat('json')">json</button>
  </div>
</template>
