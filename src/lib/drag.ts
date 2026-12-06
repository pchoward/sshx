// In-app drag and drop with pointer events.
//
// Tauri's native file-drop handler (needed to receive files from the OS)
// disables HTML5 drag and drop inside the webview on Windows, so the session
// tree, the tab bar and the file panes drag with pointer events instead.

import { create } from "zustand";

export interface DragPayload {
  /** What is dragged, e.g. "files" or "tab". */
  kind: string;
  label: string;
  data: unknown;
}

interface DragStore {
  drag: (DragPayload & { x: number; y: number }) | null;
  /** Key of the drop target under the pointer, for highlighting. */
  over: string | null;
}

/** The drag in progress, for drawing the ghost and drop highlights. */
export const useDrag = create<DragStore>(() => ({ drag: null, over: null }));

export interface DragHandlers {
  /** Called once the pointer moved past the threshold. Return false to abort. */
  onStart?: () => DragPayload | false;
  onMove?: (x: number, y: number, el: Element | null) => void;
  onDrop?: (x: number, y: number, el: Element | null) => void;
  onEnd?: () => void;
}

const THRESHOLD = 5;
/** Set briefly after a drag so the click that follows the pointerup is ignored. */
let justDragged = false;
export const consumeDragClick = () => {
  const j = justDragged;
  justDragged = false;
  return j;
};

/** Call from onPointerDown. The drag starts only after the pointer moves. */
export function beginPointerDrag(e: React.PointerEvent | PointerEvent, h: DragHandlers) {
  if (e.button !== 0) return;
  const sx = e.clientX;
  const sy = e.clientY;
  let started = false;

  const move = (ev: PointerEvent) => {
    if (!started) {
      if (Math.abs(ev.clientX - sx) < THRESHOLD && Math.abs(ev.clientY - sy) < THRESHOLD) return;
      const p = h.onStart ? h.onStart() : { kind: "", label: "", data: null };
      if (p === false) return cleanup();
      started = true;
      useDrag.setState({ drag: { ...p, x: ev.clientX, y: ev.clientY } });
      document.body.classList.add("dragging");
    }
    ev.preventDefault();
    const d = useDrag.getState().drag;
    if (d) useDrag.setState({ drag: { ...d, x: ev.clientX, y: ev.clientY } });
    h.onMove?.(ev.clientX, ev.clientY, document.elementFromPoint(ev.clientX, ev.clientY));
  };
  const up = (ev: PointerEvent) => {
    if (started) {
      justDragged = true;
      setTimeout(() => (justDragged = false), 0);
      h.onDrop?.(ev.clientX, ev.clientY, document.elementFromPoint(ev.clientX, ev.clientY));
    }
    cleanup();
  };
  const key = (ev: KeyboardEvent) => {
    if (ev.key === "Escape") {
      ev.preventDefault();
      cleanup();
    }
  };
  const cleanup = () => {
    window.removeEventListener("pointermove", move, true);
    window.removeEventListener("pointerup", up, true);
    window.removeEventListener("keydown", key, true);
    window.removeEventListener("blur", cleanup);
    if (started) {
      document.body.classList.remove("dragging");
      useDrag.setState({ drag: null, over: null });
      h.onEnd?.();
    }
  };
  window.addEventListener("pointermove", move, true);
  window.addEventListener("pointerup", up, true);
  window.addEventListener("keydown", key, true);
  window.addEventListener("blur", cleanup);
}
