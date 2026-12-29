<script setup lang="ts">
// The approval screen's call-out for a script's or command's declared access (#52): the raw diff
// shows a flip only as an `access` key appearing or vanishing, easy to miss for a claim the
// approver vouches for.
import { computed } from "vue";
import type { ChangeEntry } from "@/api";
import StatusPill from "@/components/StatusPill.vue";
import { accessChange } from "@/lib/changes";
import { accessTone } from "@/lib/tone";

const props = defineProps<{ entry: ChangeEntry }>();
const change = computed(() => accessChange(props.entry));
</script>

<template>
  <p v-if="change" class="mb-2 flex flex-wrap items-center gap-2 text-xs font-medium text-partial">
    <StatusPill
      :label="change.from ? `access: ${change.from} → ${change.to}` : `access: ${change.to}`"
      :tone="accessTone(change.to)"
    />
    <span v-if="change.to === 'read'">
      a read claim — check that the {{ entry.kind === "script" ? "source" : "shell lines" }} change nothing before
      approving
    </span>
    <span v-else>
      no longer read — approval is refused while a read endpoint lists this {{ entry.kind
      }}{{ entry.kind === "command" ? " or a read script names it" : "" }}
    </span>
  </p>
</template>
