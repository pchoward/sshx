import { create } from "zustand";
import { backend } from "../api/backend";
import type { ForwardSpec, SavedForward, TunnelView } from "../api/types";

interface TunnelStore {
  list: TunnelView[];
  init(): void;
  refresh(): Promise<void>;
  start(connId: string, name: string, spec: ForwardSpec, savedId?: string | null): Promise<string | null>;
  stop(id: string): void;
}

let started = false;

export const useTunnels = create<TunnelStore>((set, get) => ({
  list: [],
  init() {
    if (started) return;
    started = true;
    backend().then((b) => b.onTunnelsChanged(() => get().refresh()));
    get().refresh();
  },
  async refresh() {
    set({ list: await (await backend()).tunnelList() });
  },
  /** Returns the error message, or null when it runs. */
  async start(connId, name, spec, savedId = null) {
    try {
      await (await backend()).tunnelStart(connId, name, spec, savedId);
      return null;
    } catch (e) {
      return (e as { message?: string })?.message ?? String(e);
    } finally {
      get().refresh();
    }
  },
  stop(id) {
    backend()
      .then((b) => b.tunnelStop(id))
      .then(() => get().refresh());
  },
}));

export const defaultForward = (): SavedForward => ({
  id: crypto.randomUUID(),
  name: "",
  autoStart: true,
  kind: "local",
  bindHost: "127.0.0.1",
  bindPort: 0,
  targetHost: "localhost",
  targetPort: 0,
});

/** Why a forward can't be started yet, in plain words (null = fine). */
export function forwardProblem(f: ForwardSpec): string | null {
  const port = (p: number) => Number.isInteger(p) && p >= 1 && p <= 65535;
  if (f.kind === "remote" && !port(f.bindPort)) return "Enter the port the server should listen on";
  if (f.kind !== "remote" && !(f.bindPort === 0 || port(f.bindPort))) return "The listening port must be 1–65535 (0 = any free port)";
  if (!f.bindHost.trim()) return "Enter the address to listen on (127.0.0.1 = this computer only)";
  if (f.kind !== "dynamic") {
    if (!f.targetHost.trim()) return "Enter the host to forward to";
    if (!port(f.targetPort)) return "Enter the port to forward to";
  }
  return null;
}

/** Saved forwards of a session that aren't running on that connection. */
export function notRunning(saved: SavedForward[], connId: string, list: TunnelView[]): SavedForward[] {
  return saved.filter((f) => !list.some((t) => t.connId === connId && t.savedId === f.id && t.running));
}

export const specOf = (f: SavedForward): ForwardSpec => ({
  kind: f.kind,
  bindHost: f.bindHost,
  bindPort: f.bindPort,
  targetHost: f.targetHost,
  targetPort: f.targetPort,
});
