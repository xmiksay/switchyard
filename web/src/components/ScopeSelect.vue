<script setup lang="ts">
// The scope a new definition is created in. `space` is offered only to an admin (roadmap §2:
// until approvals land, only admin writes the space); everything it references must share it.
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
    <option value="space" :disabled="!canWriteSpace(session.me)">space — shared (admin)</option>
  </select>
</template>
