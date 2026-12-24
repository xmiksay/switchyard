<script setup lang="ts">
// The scope a new definition is created in. `space` is offered to an editor or admin and creates
// a draft an approver approves (roadmap 2c); everything it references must share its scope.
import type { ScopeKind } from "@/api";
import { useSessionStore } from "@/stores/session";
import { canWriteSpace } from "@/lib/scope";
import { fieldClass } from "@/lib/formStyle";

const model = defineModel<ScopeKind>({ required: true });
const session = useSessionStore();
</script>

<template>
  <select v-model="model" class="max-w-64" :class="fieldClass">
    <option value="personal">personal — only you</option>
    <option value="space" :disabled="!canWriteSpace(session.me)">space — shared (a draft to approve)</option>
  </select>
</template>
