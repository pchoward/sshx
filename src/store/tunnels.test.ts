import { describe, expect, it } from "vitest";
import type { TunnelView } from "../api/types";
import { defaultForward, forwardProblem, notRunning } from "./tunnels";

describe("tunnels", () => {
  it("explains what is missing", () => {
    const f = defaultForward();
    expect(forwardProblem(f)).toMatch(/port to forward to/);
    expect(forwardProblem({ ...f, targetPort: 5432 })).toBeNull();
    expect(forwardProblem({ ...f, kind: "dynamic" })).toBeNull();
    expect(forwardProblem({ ...f, kind: "remote", targetPort: 80 })).toMatch(/server should listen/);
    expect(forwardProblem({ ...f, bindPort: 70000, targetPort: 1 })).toMatch(/1–65535/);
    expect(forwardProblem({ ...f, bindHost: " ", targetPort: 1 })).toMatch(/address to listen/);
  });

  it("lists saved forwards that are not running on this connection", () => {
    const a = { ...defaultForward(), name: "a" };
    const b = { ...defaultForward(), name: "b" };
    const run = { connId: "c1", savedId: a.id, running: true } as TunnelView;
    expect(notRunning([a, b], "c1", [run]).map((f) => f.name)).toEqual(["b"]);
    expect(notRunning([a, b], "c2", [run]).map((f) => f.name)).toEqual(["a", "b"]);
    expect(notRunning([a], "c1", [{ ...run, running: false }]).map((f) => f.name)).toEqual(["a"]);
  });
});
