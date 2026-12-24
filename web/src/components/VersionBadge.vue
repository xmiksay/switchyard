<script setup lang="ts">
// A space object's draft (roadmap 2c): what is pending on it until an approver decides. Links to
// the change set holding it.
import type { DraftView } from "@/api";

defineProps<{ pending: DraftView }>();
</script>

<template>
  <RouterLink
    :to="`/changes/${pending.version_id}`"
    class="border border-partial/50 px-1.5 py-0.5 text-[11px] tracking-wide text-partial uppercase hover:bg-partial/10"
    :title="`pending ${pending.state} — awaiting approval`"
    @click.stop
  >
    {{ pending.state === "new" ? "new" : pending.state === "deleted" ? "deleted" : "pending" }}
  </RouterLink>
</template>
