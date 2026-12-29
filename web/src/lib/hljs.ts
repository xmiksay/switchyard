// highlight.js core with only the grammars the UI shows (#50) — loaded lazily by `highlight.ts`.
// Rune has no grammar of its own; Rust's is close enough.
import hljs from "highlight.js/lib/core";
import rust from "highlight.js/lib/languages/rust";
import bash from "highlight.js/lib/languages/bash";
import yaml from "highlight.js/lib/languages/yaml";
import json from "highlight.js/lib/languages/json";
import markdown from "highlight.js/lib/languages/markdown";

hljs.registerLanguage("rust", rust);
hljs.registerLanguage("bash", bash);
hljs.registerLanguage("yaml", yaml);
hljs.registerLanguage("json", json);
hljs.registerLanguage("markdown", markdown);

/** HTML of `code` highlighted as `lang`; highlight.js escapes the text itself. */
export function highlightHtml(code: string, lang: string): string {
  return hljs.highlight(code, { language: lang, ignoreIllegals: true }).value;
}
