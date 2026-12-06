// Monaco, bundled with the app (no CDN) and loaded only when an editor tab
// opens. The editor worker comes from Vite's ?worker import; the JSON, CSS,
// HTML and TypeScript workers are referenced by Monaco itself with
// `new URL(..., import.meta.url)`, which Vite bundles too.

import * as monaco from "monaco-editor";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";

self.MonacoEnvironment = {
  getWorker(_id: string, label: string) {
    // Language workers: undefined lets Monaco create its own.
    return label === "editorWorkerService" ? new EditorWorker() : (undefined as unknown as Worker);
  },
};

export { monaco };

/** Language id for a file name (by extension, file name or first line). */
export function languageFor(path: string, firstLine: string): string {
  const name = path.split("/").pop()!.toLowerCase();
  for (const l of monaco.languages.getLanguages()) {
    if (l.filenames?.some((f) => f.toLowerCase() === name)) return l.id;
    if (l.extensions?.some((e) => name.endsWith(e.toLowerCase()))) return l.id;
  }
  if (/^#!.*\b(ba|z|da|k)?sh\b/.test(firstLine)) return "shell";
  if (/^#!.*\bpython/.test(firstLine)) return "python";
  if (/^#!.*\b(node|deno)\b/.test(firstLine)) return "javascript";
  if (/^#!.*\bperl/.test(firstLine)) return "perl";
  for (const l of monaco.languages.getLanguages()) {
    if (l.firstLine && new RegExp(l.firstLine).test(firstLine)) return l.id;
  }
  // Common config files without an extension Monaco knows.
  if (/(^|\.)(conf|cfg|cnf)$|^(hosts|fstab|crontab|sshd_config|ssh_config)$/.test(name)) return "ini";
  return "plaintext";
}
