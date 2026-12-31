<script setup lang="ts">
// The switchyard Claude Code skill (#48): the server builds it from its own docs, so a client agent
// learns the version it talks to. A plain link — the route is public, no session or API wrapper.
import CodeBlock from "@/components/code/CodeBlock.vue";

const INSTALL = "unzip -tq switchyard.zip && rm -rf ~/.claude/skills/switchyard && unzip -q -d ~/.claude/skills/ switchyard.zip";
</script>

<template>
  <div class="flex flex-col gap-2">
    <p class="text-xs text-ink-dim">
      Teach a client agent how switchyard works:
      <a href="/skill/switchyard.zip" download class="text-read hover:underline">download the switchyard skill</a>
      and unpack it into Claude Code's skills (creates <code>~/.claude/skills/switchyard/</code>). It matches
      this server's version — download it again after an upgrade.
    </p>
    <CodeBlock :code="INSTALL" lang="shell" />
  </div>
</template>
