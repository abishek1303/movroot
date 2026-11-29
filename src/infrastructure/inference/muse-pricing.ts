import prices from "../../../fixtures/muse-ember-pricing.json";
import type {
  CostEstimate,
  Usage,
} from "../../features/inference/application/contracts";

export const emberPricing = { ...prices, currency: "USD" } as const;

export function estimateEmberCost(usage: Usage): CostEstimate | undefined {
  const rates =
    usage.inputTokens > emberPricing.longContextAbove
      ? emberPricing.long
      : emberPricing.standard;
  const cached = usage.cachedInputTokens ?? 0;
  const nanodollars =
    cached * rates.cached +
    (usage.inputTokens - cached) * rates.input +
    usage.outputTokens * rates.output;
  if (!Number.isSafeInteger(nanodollars) || nanodollars < 0) return undefined;
  return {
    currency: emberPricing.currency,
    nanodollars,
    upperEstimate:
      usage.cachedInputTokens === undefined && usage.inputTokens > 0,
  };
}
