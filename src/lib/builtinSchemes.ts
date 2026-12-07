// Built-in terminal colour schemes. Colour values from each theme's published
// palette (all MIT or similarly permissive): Windows Terminal (Campbell,
// One Half, Tango, Solarized variants), Dracula, Nord, Gruvbox, Tokyo Night,
// Catppuccin, Ubuntu.

import type { TerminalScheme } from "./terminalSchemes";

// Order: background, foreground, then the 16 ANSI colours (black, red, green,
// yellow, blue, magenta, cyan, white, then the bright ones); cursor and
// selection are optional.
type Palette = [bg: string, fg: string, ...ansi: string[]];

const keys = [
  "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
  "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite",
] as const;

function scheme(name: string, [background, foreground, ...ansi]: Palette, extra: { cursor?: string; selection?: string } = {}): TerminalScheme {
  if (ansi.length !== 16) throw new Error(`${name}: needs 16 ANSI colours`);
  const theme: TerminalScheme["theme"] = { background, foreground, cursor: extra.cursor ?? foreground, cursorAccent: background };
  if (extra.selection) theme.selectionBackground = extra.selection;
  keys.forEach((k, i) => (theme[k] = ansi[i]));
  return { name, theme };
}

const tango = ["#000000", "#cc0000", "#4e9a06", "#c4a000", "#3465a4", "#75507b", "#06989a", "#d3d7cf",
  "#555753", "#ef2929", "#8ae234", "#fce94f", "#729fcf", "#ad7fa8", "#34e2e2", "#eeeeec"];
const solarized = ["#002b36", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
  "#073642", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3"];

export const builtinSchemes: TerminalScheme[] = [
  scheme("Campbell", ["#0c0c0c", "#cccccc",
    "#0c0c0c", "#c50f1f", "#13a10e", "#c19c00", "#0037da", "#881798", "#3a96dd", "#cccccc",
    "#767676", "#e74856", "#16c60c", "#f9f1a5", "#3b78ff", "#b4009e", "#61d6d6", "#f2f2f2"]),
  scheme("Catppuccin Latte", ["#eff1f5", "#4c4f69",
    "#5c5f77", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#acb0be",
    "#6c6f85", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#bcc0cc"], { cursor: "#dc8a78", selection: "#acb0be" }),
  scheme("Catppuccin Mocha", ["#1e1e2e", "#cdd6f4",
    "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
    "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8"], { cursor: "#f5e0dc", selection: "#585b70" }),
  scheme("Dracula", ["#282a36", "#f8f8f2",
    "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2",
    "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff"], { selection: "#44475a" }),
  scheme("Gruvbox Dark", ["#282828", "#ebdbb2",
    "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
    "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2"], { selection: "#504945" }),
  scheme("Gruvbox Light", ["#fbf1c7", "#3c3836",
    "#fbf1c7", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#7c6f64",
    "#928374", "#9d0006", "#79740e", "#b57614", "#076678", "#8f3f71", "#427b58", "#3c3836"], { selection: "#d5c4a1" }),
  scheme("Nord", ["#2e3440", "#d8dee9",
    "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
    "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4"], { selection: "#434c5e" }),
  scheme("One Half Dark", ["#282c34", "#dcdfe4",
    "#282c34", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#dcdfe4",
    "#5a6374", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#dcdfe4"], { selection: "#474e5d" }),
  scheme("One Half Light", ["#fafafa", "#383a42",
    "#383a42", "#e45649", "#50a14f", "#c18301", "#0184bc", "#a626a4", "#0997b3", "#fafafa",
    "#4f525d", "#df6c75", "#98c379", "#e4c07a", "#61afef", "#c577dd", "#56b5c1", "#ffffff"], { selection: "#bfceff" }),
  scheme("Solarized Dark", ["#002b36", "#839496", ...solarized], { selection: "#073642" }),
  scheme("Solarized Light", ["#fdf6e3", "#657b83", ...solarized], { cursor: "#002b36", selection: "#eee8d5" }),
  scheme("Tango Dark", ["#000000", "#d3d7cf", ...tango]),
  scheme("Tango Light", ["#ffffff", "#555753", ...tango]),
  scheme("Tokyo Night", ["#1a1b26", "#c0caf5",
    "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
    "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5"], { selection: "#33467c" }),
  scheme("Ubuntu", ["#300a24", "#eeeeec", "#2e3436", ...tango.slice(1)]),
];
