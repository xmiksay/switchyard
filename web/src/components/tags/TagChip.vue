<script setup lang="ts">
// One tag (#53): its name on its own background, the text black or white by WCAG contrast
// (`lib/tagColor`); no colour → the theme's default pair. The description is the tooltip.
import { computed } from "vue";
import type { Tag } from "@/api";
import { tagChipStyle } from "@/lib/tagColor";

const props = defineProps<{ tag: Tag }>();
const style = computed(() => tagChipStyle(props.tag.color));
</script>

<template>
  <span
    class="inline-flex items-center rounded-sm px-1.5 py-0.5 text-[11px] leading-tight ring-1 ring-black/20 ring-inset"
    :class="style ? '' : 'bg-tag text-tag-ink'"
    :style="style ?? undefined"
    :title="tag.description || tag.slug"
  ><slot>{{ tag.name }}</slot></span>
</template>
