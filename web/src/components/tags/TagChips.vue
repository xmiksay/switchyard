<script setup lang="ts">
// An object's tags as chips (#53). A slug the tag store does not hold is hidden.
import { computed, onMounted } from "vue";
import { useTagsStore } from "@/stores/tags";
import TagChip from "./TagChip.vue";

const props = defineProps<{ tags?: readonly string[] }>();
const store = useTagsStore();
onMounted(store.ensure);
const shown = computed(() => store.known(props.tags));
</script>

<template>
  <span v-if="shown.length === 0" class="text-xs text-ink-faint">—</span>
  <span v-else class="inline-flex flex-wrap gap-1">
    <TagChip v-for="t in shown" :key="t.slug" :tag="t" />
  </span>
</template>
