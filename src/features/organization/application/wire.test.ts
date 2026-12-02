import { describe, expect, it } from "vitest";
import { z } from "zod";
import manifest from "../../../../fixtures/organization-v2.json";
import { fitsRequest, outputBudget, reserveNanodollars } from "./planning";
import { organizationWire, validateChoices } from "./wire";

describe("organization requests", () => {
  it("keeps the bundled provider schemas in sync with the wire contracts", () => {
    for (const stage of Object.keys(
      organizationWire,
    ) as (keyof typeof organizationWire)[]) {
      const schema = z.toJSONSchema(organizationWire[stage], {
        target: "draft-07",
      });
      delete schema.$schema;
      expect(manifest.stages[stage].schema).toEqual(schema);
      expect(manifest.stages[stage].name).toBe(`org_${stage}_v2`);
    }
  });

  it("accounts for both final encoded bytes and requested output", () => {
    const { tokens } = outputBudget(100, 128);
    expect(fitsRequest(65_000, tokens, "direct")).toBe(true);
    expect(fitsRequest(100_000, tokens, "direct")).toBe(false);
    expect(fitsRequest(65_000, outputBudget(300, 128).tokens, "direct")).toBe(
      false,
    );
    expect(reserveNanodollars(96 * 1024, 12_000)).toBe(49_948_800);
  });

  it("separates explicit root moves from renaming in the current parent", () => {
    const choice = { f: "one", d: null, r: "clearName" };
    for (const [k, n, valid] of [
      ["root", null, true],
      ["current", "new-stem", true],
      ["current", null, false],
      ["folder", "new-stem", false],
    ] as const) {
      expect(
        organizationWire.assign.safeParse({ choices: [{ ...choice, k, n }] })
          .success,
      ).toBe(valid);
    }
  });

  it("requires one validated disposition for each file and refuses unknown folders", () => {
    const choice = {
      f: "f1",
      k: "folder",
      d: "d1",
      n: null,
      r: "project",
    } as const;
    const limits = {
      aliases: new Set(["f1", "f2"]),
      destinations: new Set(["d1"]),
      stems: 2,
    };
    const keep = {
      f: "f2",
      k: "keep",
      d: null,
      n: null,
      r: "unrelated",
    } as const;
    expect(validateChoices([choice, keep], limits)).toBe(true);
    expect(validateChoices([choice], limits)).toBe(false);
    expect(validateChoices([choice, choice], limits)).toBe(false);
    expect(validateChoices([{ ...choice, d: "d2" }, keep], limits)).toBe(false);
    expect(
      organizationWire.assign.safeParse({ choices: [choice], folders: [] })
        .success,
    ).toBe(false);
  });
});
