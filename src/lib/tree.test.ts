import { describe, expect, it } from "vitest";
import {
  cloneWithNewIds,
  collectSessions,
  findNode,
  moveNode,
  newFolder,
  newSession,
  parentOf,
  parseTarget,
  removeNodes,
  searchSessions,
  visibleRows,
} from "./tree";
import type { Folder, TreeNode } from "../api/types";

function fixture() {
  const a = newSession({ name: "web01", host: "10.0.0.1", username: "deploy" });
  const b = newSession({ name: "web02", host: "10.0.0.2", username: "deploy" });
  const c = newSession({ name: "fw", host: "192.0.2.1", username: "admin" });
  const prod: Folder = { ...newFolder("Prod"), children: [a, b] };
  const sub: Folder = { ...newFolder("Sub"), children: [c] };
  const net: Folder = { ...newFolder("Net"), children: [sub] };
  const nodes: TreeNode[] = [prod, net];
  return { a, b, c, prod, sub, net, nodes };
}

const names = (ns: TreeNode[]): unknown[] => ns.map((n) => (n.type === "folder" ? [n.name, names(n.children)] : n.name));

describe("tree", () => {
  it("moves before/after/inside", () => {
    const { a, b, c, prod, net, nodes } = fixture();
    expect(names(moveNode(nodes, b.id, a.id, "before"))).toEqual([["Prod", ["web02", "web01"]], ["Net", [["Sub", ["fw"]]]]]);
    expect(names(moveNode(nodes, c.id, a.id, "after"))).toEqual([["Prod", ["web01", "fw", "web02"]], ["Net", [["Sub", []]]]]);
    expect(names(moveNode(nodes, a.id, prod.id, "before"))).toEqual(["web01", ["Prod", ["web02"]], ["Net", [["Sub", ["fw"]]]]]);
    const inside = moveNode(nodes, a.id, net.id, "inside");
    expect(names(inside)).toEqual([["Prod", ["web02"]], ["Net", [["Sub", ["fw"]], "web01"]]]);
  });

  it("rejects invalid moves", () => {
    const { a, b, net, sub, nodes } = fixture();
    expect(moveNode(nodes, net.id, sub.id, "inside")).toBe(nodes); // into own descendant
    expect(moveNode(nodes, a.id, a.id, "before")).toBe(nodes);
    expect(moveNode(nodes, a.id, b.id, "inside")).toBe(nodes); // session is not a folder
  });

  it("collects sessions from folders and items without duplicates", () => {
    const { a, c, net, nodes } = fixture();
    const got = collectSessions(nodes, new Set([net.id, c.id, a.id]));
    expect(got.map((s) => s.name)).toEqual(["web01", "fw"]);
  });

  it("searches name, host and user@host", () => {
    const { nodes } = fixture();
    expect(searchSessions(nodes, "WEB").map((r) => r.session.name)).toEqual(["web01", "web02"]);
    expect(searchSessions(nodes, "admin@192").map((r) => [r.session.name, r.path])).toEqual([["fw", ["Net", "Sub"]]]);
  });

  it("visible rows respect collapsed folders", () => {
    const { net, nodes } = fixture();
    expect(visibleRows(nodes).length).toBe(6);
    const collapsed = nodes.map((n) => (n.id === net.id ? { ...n, expanded: false } : n));
    expect(visibleRows(collapsed).length).toBe(4);
  });

  it("parent, remove and clone", () => {
    const { a, c, sub, prod, nodes } = fixture();
    expect(parentOf(nodes, c.id)).toBe(sub.id);
    expect(parentOf(nodes, prod.id)).toBe(null);
    expect(parentOf(nodes, "nope")).toBeUndefined();
    expect(findNode(removeNodes(nodes, new Set([a.id])), a.id)).toBeNull();
    const copy = cloneWithNewIds(prod) as Folder;
    expect(copy.id).not.toBe(prod.id);
    expect(copy.children[0].id).not.toBe(a.id);
  });

  it("parses quick-connect targets", () => {
    expect(parseTarget("root@web01:2222")).toEqual({ host: "web01", port: 2222, username: "root" });
    expect(parseTarget("10.0.0.1", "me")).toEqual({ host: "10.0.0.1", port: 22, username: "me" });
    expect(parseTarget("admin@[2001:db8::1]:2200")).toEqual({ host: "2001:db8::1", port: 2200, username: "admin" });
    expect(parseTarget("2001:db8::1")).toEqual({ host: "2001:db8::1", port: 22, username: "" });
  });
});
