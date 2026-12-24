<script setup lang="ts">
// Where a definition lives — the shared space or someone's personal space (design §2).
import { computed } from "vue";
import type { ScopeFields } from "@/api";
import { useSessionStore } from "@/stores/session";
import VersionBadge from "@/components/VersionBadge.vue";

const props = defineProps<{ item: ScopeFields }>();
const session = useSessionStore();

const label = computed(() => {
  if (props.item.scope === "space") return "space";
  return props.item.owner_id && props.item.owner_id === session.me?.id ? "personal" : "personal · other user";
});
</script>

<template>
  <span class="inline-flex items-center gap-1.5">
    <span
      class="rounded px-1.5 py-0.5 text-xs"
      :class="item.scope === 'space' ? 'border border-border text-ink-dim' : 'text-ink-faint'"
      >{{ label }}</span
    >
    <VersionBadge v-if="item.pending" :pending="item.pending" />
  </span>
</template>
