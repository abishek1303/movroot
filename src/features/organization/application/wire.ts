import { z } from "zod";

const fileRef = z.string();
const folderRef = z.string();
const folder = z.strictObject({
  id: folderRef,
  parent: folderRef.nullable(),
  name: z.string(),
  rule: z.string(),
  why: z.string(),
  evidence: z.array(fileRef),
});
const choice = z
  .strictObject({
    f: fileRef,
    k: z.enum(["keep", "review", "current", "root", "folder"]),
    d: folderRef.nullable(),
    n: z.string().nullable(),
    r: z.enum([
      "project",
      "activity",
      "record",
      "existingFit",
      "clearName",
      "unrelated",
      "lowEvidence",
      "overlap",
      "novel",
    ]),
  })
  .refine(({ k, d, n }) => {
    switch (k) {
      case "keep":
      case "review":
        return d === null && n === null;
      case "current":
        return d === null && n !== null;
      case "root":
        return d === null;
      case "folder":
        return d !== null;
    }
  }, "Invalid destination and name combination");

export const organizationWire = {
  direct: z.strictObject({
    folders: z.array(folder),
    choices: z.array(choice),
  }),
  evidence: z.strictObject({
    themes: z.array(
      z.strictObject({
        label: z.string(),
        cue: z.string(),
        evidence: z.array(fileRef),
        signal: z.enum(["theme", "emerging", "ambiguous"]),
      }),
    ),
  }),
  taxonomy: z.strictObject({ folders: z.array(folder) }),
  assign: z.strictObject({ choices: z.array(choice) }),
};

export type OrganizationStage = keyof typeof organizationWire;
export type Folder = z.infer<typeof folder>;
export type Choice = z.infer<typeof choice>;

export interface ChoiceLimits {
  aliases: ReadonlySet<string>;
  destinations: ReadonlySet<string>;
  stems: number;
}

export function validateChoices(
  choices: readonly Choice[],
  { aliases, destinations, stems }: ChoiceLimits,
): boolean {
  const seen = new Set<string>();
  let renamed = 0;
  for (const { f, k, d, n, r } of choices) {
    if (!aliases.has(f) || seen.has(f)) return false;
    seen.add(f);
    if (
      k === "keep" &&
      (d !== null || n !== null || !["unrelated", "existingFit"].includes(r))
    )
      return false;
    if (
      k === "review" &&
      (d !== null ||
        n !== null ||
        !["lowEvidence", "overlap", "novel"].includes(r))
    )
      return false;
    if (
      !["keep", "review"].includes(k) &&
      ((k === "current" && (d !== null || n === null)) ||
        (k === "root" && d !== null) ||
        (k === "folder" && d === null) ||
        !["project", "activity", "record", "existingFit", "clearName"].includes(
          r,
        ))
    )
      return false;
    if (d !== null && !destinations.has(d)) return false;
    if (
      n !== null &&
      (++renamed > stems || new TextEncoder().encode(n).length > 80)
    )
      return false;
  }
  return seen.size === aliases.size;
}
