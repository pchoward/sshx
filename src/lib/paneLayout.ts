export type SplitDirection = "sideBySide" | "stacked";

export interface PaneSplit {
  direction: SplitDirection;
  first: string;
  second: string;
  ratio: number;
}

export function focusPane(split: PaneSplit | null, active: string | null, next: string): PaneSplit | null {
  if (!split || split.first === next || split.second === next) return split;
  return active === split.second ? { ...split, second: next } : { ...split, first: next };
}

export function createSplit(
  split: PaneSplit | null,
  direction: SplitDirection,
  active: string,
  other: string,
): PaneSplit | null {
  if (active === other) return split;
  if (split && [split.first, split.second].includes(active) && [split.first, split.second].includes(other)) {
    return { ...split, direction };
  }
  return { direction, first: active, second: other, ratio: 0.5 };
}

export function splitRatio(ratio: number): number {
  return Math.min(0.8, Math.max(0.2, ratio));
}
