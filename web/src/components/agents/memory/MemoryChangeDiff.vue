<script setup lang="ts">
// One logged memory change opened (#65): its text before and after as a line diff — a create
// has no before, a delete no after.
import { onMounted, ref } from "vue";
import { agentMemoryApi, errorMessage } from "@/api";
import type { MemoryChangeView } from "@/api";
import LineDiff from "@/components/code/LineDiff.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";

const props = defineProps<{ slug: string; id: number }>();
const change = ref<MemoryChangeView | null>(null);
const error = ref<string | null>(null);

async function load(): Promise<void> {
  error.value = null;
  try {
    change.value = await agentMemoryApi.change(props.slug, props.id);
  } catch (e) {
    error.value = errorMessage(e);
  }
}
onMounted(load);
</script>

<template>
  <ErrorState v-if="error" :message="error" @retry="load" />
  <LoadingState v-else-if="!change" label="loading change" />
  <div v-else class="flex flex-col gap-2">
    <p class="text-xs text-ink-dim">
      <span class="font-mono">{{ change.file }}.md</span>
      <template v-if="change.base_version !== null"> · version {{ change.base_version }} → {{ change.version }}</template>
      <template v-else> · version {{ change.version }}</template>
      <template v-if="change.kind === 'conflict'"> — written from a stale version: merged, or a delete that kept the newer text</template>
    </p>
    <LineDiff :before="change.before ?? ''" :after="change.after ?? ''" />
  </div>
</template>
