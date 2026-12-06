// Regex highlighting of terminal text (display only; nothing is changed in
// what the server sent). Pure helpers; TerminalView applies the matches as
// xterm decorations.

import type { HighlightRule, Snippet } from "../api/types";

export const HIGHLIGHT_COLORS: [string, string][] = [
  ["#e5534b", "Red"],
  ["#d29922", "Amber"],
  ["#3fb950", "Green"],
  ["#4493f8", "Blue"],
  ["#bc8cff", "Purple"],
  ["#39c5cf", "Cyan"],
];

/** Built-in rules (used until you change the list). */
export const DEFAULT_HIGHLIGHTS: HighlightRule[] = [
  { id: "00000000-0000-4000-8000-0000000000a1", pattern: "\\b(error|errors|failed|failure|fatal|denied|refused)\\b", color: "#e5534b", caseSensitive: false, enabled: true },
  { id: "00000000-0000-4000-8000-0000000000a2", pattern: "\\b(warn|warning|warnings|deprecated)\\b", color: "#d29922", caseSensitive: false, enabled: true },
  { id: "00000000-0000-4000-8000-0000000000a3", pattern: "\\b(ok|success|succeeded|passed|up)\\b", color: "#3fb950", caseSensitive: false, enabled: false },
  { id: "00000000-0000-4000-8000-0000000000a4", pattern: "\\b(?:\\d{1,3}\\.){3}\\d{1,3}\\b", color: "#39c5cf", caseSensitive: false, enabled: false },
];

export interface CompiledRule {
  re: RegExp;
  color: string;
}

/** Why a pattern is unusable, or null. */
export function patternProblem(pattern: string): string | null {
  if (!pattern) return "Enter a pattern";
  try {
    const re = new RegExp(pattern, "g");
    if (re.test("")) return "The pattern matches empty text";
    return null;
  } catch (e) {
    return (e as Error).message.replace(/^Invalid regular expression: /, "");
  }
}

export function compileRules(rules: HighlightRule[]): CompiledRule[] {
  return rules
    .filter((r) => r.enabled && !patternProblem(r.pattern))
    .map((r) => ({ re: new RegExp(r.pattern, r.caseSensitive ? "g" : "gi"), color: r.color }));
}

export interface Match {
  start: number;
  end: number;
  color: string;
}

/** Matches in one line; earlier rules win where matches overlap. */
export function findMatches(line: string, rules: CompiledRule[], limit = 50): Match[] {
  const out: Match[] = [];
  for (const r of rules) {
    r.re.lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = r.re.exec(line)) && out.length < limit) {
      if (m[0].length === 0) {
        r.re.lastIndex++;
        continue;
      }
      const start = m.index;
      const end = start + m[0].length;
      if (!out.some((o) => start < o.end && end > o.start)) out.push({ start, end, color: r.color });
    }
  }
  return out.sort((a, b) => a.start - b.start);
}

/** What a button sends: line breaks become Enter (CR), plus Enter if asked. */
export function snippetData(s: Pick<Snippet, "text" | "enter">): string {
  const body = s.text.replace(/\r\n|\n|\r/g, "\r");
  return s.enter && !body.endsWith("\r") ? body + "\r" : body;
}
