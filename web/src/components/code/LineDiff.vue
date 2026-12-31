<script setup lang="ts">
// Two texts as a line diff (`lib/lineDiff`): kept lines dim, removed red with `-`, added green
// with `+`; a tab, CR or trailing space drawn visibly. The change-set diff and an agent's memory
// (a change's before/after, a stale save's stored vs. mine) both show it.
import { computed } from "vue";
import { lineDiff, visibleWhitespace } from "@/lib/lineDiff";

const props = defineProps<{ before: string; after: string }>();
const lines = computed(() => lineDiff(props.before, props.after));
</script>

<template>
  <pre class="overflow-x-auto font-mono text-xs leading-5"><template
      v-for="(line, i) in lines"
      :key="i"
    ><span
      :class="line.op === 'added' ? 'bg-ok/10 text-ok' : line.op === 'removed' ? 'bg-error/10 text-error' : 'text-ink-dim'"
    >{{ line.op === "added" ? "+ " : line.op === "removed" ? "- " : "  "
    }}<template v-for="(piece, j) in visibleWhitespace(line.text)" :key="j"
      ><span v-if="piece.ws" class="text-ink-faint">{{ piece.text }}</span
      ><template v-else>{{ piece.text }}</template></template
    >
</span></template></pre>
</template>
