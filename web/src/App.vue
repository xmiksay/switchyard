<script setup lang="ts">
import AppShell from "@/components/AppShell.vue";
</script>

<!-- Keyed by path: a view reused for another slug (a link from one endpoint to another) mounts
     afresh instead of showing — and acting on — the previous object. Query changes keep it. -->
<template>
  <AppShell>
    <RouterView :key="$route.path" />
  </AppShell>
</template>
