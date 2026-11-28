import { expect, test } from "vitest";
import { rankCategories } from "./AnalyzeSummary";

test("ranks a large synthetic collection and resolves stable category icons", () => {
  const items = Array.from({ length: 10_000 }, (_, index) => ({
    name: "Category " + (index % 5),
    icon: index % 2 === 0 ? ("wallet" as const) : ("plane" as const),
  }));
  const ranked = rankCategories([...items, { name: "Documents" }]);
  expect(
    ranked.slice(0, 3).map(({ name, count, icon }) => [name, count, icon]),
  ).toEqual([
    ["Category 0", 2000, "plane"],
    ["Category 1", 2000, "plane"],
    ["Category 2", 2000, "plane"],
  ]);
  expect(ranked.slice(3).reduce((sum, { count }) => sum + count, 0)).toBe(4001);
  expect(ranked.at(-1)?.icon).toBe("folder");
  expect(rankCategories([{ name: "New category" }])[0]?.icon).toBe("folder");
});
