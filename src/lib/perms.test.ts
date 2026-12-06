import { describe, expect, it } from "vitest";
import { bitStates, octalOf, parseOctal, symbolic, toChange } from "./perms";

describe("perms", () => {
  it("one file: plain states, octal and symbolic", () => {
    const s = bitStates([0o644]);
    expect(octalOf(s)).toBe("644");
    expect(symbolic(s)).toBe("rw-r--r--");
    expect(toChange(s)).toEqual({ set: 0o644, clear: 0o7777 & ~0o644 });
  });

  it("several files: differing bits are mixed and left alone", () => {
    const s = bitStates([0o644, 0o640]);
    expect(s.get(0o4)).toBe("mixed");
    expect(octalOf(s)).toBeNull();
    expect(symbolic(s)).toBe("rw-r--?--");
    const c = toChange(s);
    expect(c.set & 0o4).toBe(0);
    expect(c.clear & 0o4).toBe(0);
  });

  it("special bits", () => {
    expect(symbolic(bitStates([0o4755]))).toBe("rwsr-xr-x");
    expect(symbolic(bitStates([0o1777]))).toBe("rwxrwxrwt");
    expect(symbolic(bitStates([0o2640]))).toBe("rw-r-S---");
    expect(octalOf(bitStates([0o4755]))).toBe("4755");
  });

  it("parses octal text", () => {
    expect(octalOf(parseOctal("0750")!)).toBe("750");
    expect(parseOctal("8")).toBeNull();
    expect(parseOctal("12345")).toBeNull();
  });
});
