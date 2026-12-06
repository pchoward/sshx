import { beforeEach, describe, expect, it } from "vitest";
import { useApp, type Tab } from "./app";

const info = { connId: "c1", host: "h", port: 22, username: "u" } as Tab["info"];
const sftp: Tab = {
  id: "s1",
  kind: "sftp",
  title: "srv",
  terminal: {} as Tab["terminal"],
  state: "connected",
  logPath: null,
  connectSeq: 1,
  info,
  linkedTo: "term1",
};
const editors = () => useApp.getState().tabs.filter((t) => t.kind === "editor");

describe("editor tabs", () => {
  beforeEach(() => useApp.setState({ tabs: [sftp], activeTabId: "s1", confirm: null }));

  it("opens one tab per file, on the browser's connection and terminal", () => {
    const a = useApp.getState();
    a.openEditor("s1", "/etc/app.conf");
    a.openEditor("s1", "/etc/app.conf");
    expect(editors()).toHaveLength(1);
    const e = editors()[0];
    expect(e).toMatchObject({ title: "app.conf", edit: { connId: "c1", path: "/etc/app.conf" }, linkedTo: "term1", state: "connected" });
    expect(useApp.getState().activeTabId).toBe(e.id);
  });

  it("asks before closing with unsaved changes", () => {
    const a = useApp.getState();
    a.openEditor("s1", "/x.txt");
    const id = editors()[0].id;
    a.setDirty(id, true);
    a.closeTab(id);
    expect(editors()).toHaveLength(1);
    const c = useApp.getState().confirm!;
    expect(c.title).toBe("Unsaved changes");
    c.onConfirm();
    expect(editors()).toHaveLength(0);
  });

  it("closes a saved editor at once", () => {
    const a = useApp.getState();
    a.openEditor("s1", "/x.txt");
    a.closeTab(editors()[0].id);
    expect(editors()).toHaveLength(0);
    expect(useApp.getState().confirm).toBeNull();
  });
});
