import { describe, expect, it } from "vitest";
import type { InstanceView } from "@/api";
import { toInstanceBody } from "./instances";

describe("toInstanceBody", () => {
  it("keeps only the fields the server's InstanceBody accepts", () => {
    const view: InstanceView = {
      slug: "crm",
      scope: "space",
      tags: ["prod"],
      broken: false,
      service: "crm-api",
      authorization: "crm-obo",
      scopes: ["api://crm/.default"],
      audience: null,
      bound_origin: "https://crm.example.com",
    };
    const body = toInstanceBody(view);
    expect(Object.keys(body).sort()).toEqual(["audience", "authorization", "bound_origin", "scopes", "service"]);
    expect(body).toEqual({
      service: "crm-api",
      authorization: "crm-obo",
      scopes: ["api://crm/.default"],
      audience: null,
      bound_origin: "https://crm.example.com",
    });
  });

  it("drops a blank bound origin", () => {
    const body = toInstanceBody({ service: "s", authorization: null, scopes: [], bound_origin: "" });
    expect(body.bound_origin).toBeUndefined();
    expect(JSON.parse(JSON.stringify(body))).toEqual({ service: "s", authorization: null, scopes: [], audience: null });
  });
});
