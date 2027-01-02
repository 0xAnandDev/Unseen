import { describe, expect, it } from "vitest";
import { canTry, curl, endpoints, exampleBody, fillPath, groupByTag, typeLabel, type Spec } from "./spec";

// The committed snapshot of GET /api/openapi.json (kept in sync by an API test).
const load = async () => (await import("../../../docs/openapi.json")).default as unknown as Spec;

describe("OpenAPI helpers", () => {
  it("lists every operation, grouped in the spec's tag order", async () => {
    const spec = await load();
    const all = endpoints(spec);
    expect(all.length).toBeGreaterThanOrEqual(14);
    expect(groupByTag(spec, all).map((g) => g.name)).toEqual(['sandbox', 'cases', 'review', 'partners', 'service']);
  });

  it("builds request examples from the schemas", async () => {
    const spec = await load();
    const search = endpoints(spec).find((e) => e.path === "/api/hashes/search")!;
    const body = JSON.parse(exampleBody(spec, search.op)!);
    expect(body.hash).toMatch(/^[0-9a-f]{64}$/);
    expect(body.max_distance).toBe(31);
  });

  it("writes curl with auth headers and path values", async () => {
    const spec = await load();
    const del = endpoints(spec).find((e) => e.method === "delete")!;
    const cmd = curl(spec, del, "https://api.test", null, { case_id: "abc" });
    expect(cmd).toContain("curl -X DELETE 'https://api.test/api/hashes/abc'");
    expect(cmd).toContain("x-secret-key: <secret_key>");
    expect(canTry(del)).toBe(false);
  });

  it("never offers live calls for real cases", async () => {
    const spec = await load();
    expect(endpoints(spec).filter((e) => e.tag === "cases").some(canTry)).toBe(false);
  });

  it("labels types readably", () => {
    expect(typeLabel({ type: ["integer", "null"], format: "int32" })).toBe("integer (int32) | null");
    expect(typeLabel({ type: "array", items: { $ref: "#/components/schemas/Match" } })).toBe("array of Match");
    expect(fillPath("/a/{id}/b", { id: "x y" })).toBe("/a/x%20y/b");
  });
});
