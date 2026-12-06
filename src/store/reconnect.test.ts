import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MAX_RETRIES, isRetriable, rememberRemotePath, retryDelay, useApp, type Tab } from "./app";

const tab = (p: Partial<Tab> = {}): Tab => ({
  id: "t1",
  kind: "terminal",
  title: "t",
  terminal: {} as Tab["terminal"],
  state: "connected",
  logPath: null,
  connectSeq: 1,
  ...p,
});
const get = () => useApp.getState().tabs[0];
const ev = useApp.getState().onTabEvent;

describe("auto-reconnect", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    useApp.setState({ tabs: [tab()] });
  });
  afterEach(() => vi.useRealTimers());

  it("backs off 2, 4, 8, 16, 30 s", () => {
    expect([1, 2, 3, 4, 5, 9].map(retryDelay)).toEqual([2000, 4000, 8000, 16000, 30000, 30000]);
  });

  it("does not retry what another try won't fix", () => {
    expect(isRetriable("Could not reach the server")).toBe(true);
    expect(isRetriable("Connection timed out")).toBe(true);
    expect(isRetriable("Authentication failed")).toBe(false);
    expect(isRetriable("The server's host key changed")).toBe(false);
    expect(isRetriable("Could not connect through the proxy: the proxy rejected the user name or password")).toBe(false);
  });

  it("retries a lost connection and returns to the last folder", () => {
    useApp.setState({ tabs: [tab({ cwd: "/var/log" })] });
    ev("t1", { type: "state", state: "lost" });
    expect(get().retry?.attempt).toBe(1);
    vi.advanceTimersByTime(2000);
    expect(get()).toMatchObject({ connectSeq: 2, state: "connecting", startDir: "/var/log" });
    ev("t1", { type: "error", message: "Could not reach the server", detail: "" });
    ev("t1", { type: "state", state: "failed" });
    expect(get().retry?.attempt).toBe(2);
    vi.advanceTimersByTime(4000);
    expect(get().connectSeq).toBe(3);
    ev("t1", { type: "state", state: "connected" });
    expect(get().retry).toBeUndefined();
  });

  it("file browser returns to its last remote folder", () => {
    useApp.setState({ tabs: [tab({ kind: "sftp", startDir: "/home" })] });
    rememberRemotePath("t1", "/srv/www");
    ev("t1", { type: "state", state: "lost" });
    vi.advanceTimersByTime(2000);
    expect(get().startDir).toBe("/srv/www");
  });

  it("stops on a login error, after the last attempt, or when disabled", () => {
    ev("t1", { type: "state", state: "lost" });
    vi.advanceTimersByTime(2000);
    ev("t1", { type: "error", message: "Authentication failed", detail: "" });
    ev("t1", { type: "state", state: "failed" });
    expect(get().retry).toBeUndefined();

    useApp.setState({ tabs: [tab({ retry: { attempt: MAX_RETRIES, at: 0 }, state: "connecting" })] });
    ev("t1", { type: "error", message: "timed out", detail: "" });
    ev("t1", { type: "state", state: "failed" });
    expect(get().retry).toBeUndefined();

    useApp.setState({ tabs: [tab({ info: { autoReconnect: false } as Tab["info"] })] });
    ev("t1", { type: "state", state: "lost" });
    expect(get().retry).toBeUndefined();
  });

  it("cancel stops the countdown", () => {
    ev("t1", { type: "state", state: "lost" });
    useApp.getState().cancelReconnect("t1");
    vi.advanceTimersByTime(60000);
    expect(get()).toMatchObject({ connectSeq: 1, retry: undefined });
  });
});
