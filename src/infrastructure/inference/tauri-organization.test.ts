import { afterEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { tauriOrganization } from "./tauri-organization";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const send = vi.mocked(invoke);
const sessionId = "25df5aa5-3cb0-4f03-bf9c-76a3b4c6dcca";
const scope = { scopeId: sessionId, listingGeneration: sessionId };
const receipt = "45fc1471-9267-4a87-90bf-b763532a0130";

afterEach(() => send.mockReset());

it.each([true, false])(
  "returns a matching native verdict after Zod validation (%s)",
  async (valid) => {
    let finish: (id: string) => void = () => {
      throw new Error("run must start first");
    };
    send.mockImplementation((command, args) => {
      switch (command) {
        case "file_analysis_session":
          return Promise.resolve(sessionId);
        case "start_organization_run":
          expect(args).toMatchObject({
            request: {
              binding: { ...scope, sessionId },
              originalImages: false,
              selected: [scope.scopeId],
              retryPossible: false,
            },
          });
          return new Promise<string>((resolve) => {
            finish = resolve;
          });
        case "organization_run_updates":
          return Promise.resolve({
            preview: [],
            candidate: {
              schema: "direct",
              receipt,
              value: valid ? { folders: [], choices: [] } : { folders: [] },
            },
          });
        case "validate_organization_results":
          expect(args).toMatchObject({
            binding: { ...scope, sessionId },
            receipt,
            accepted: valid,
          });
          finish(receipt);
          return Promise.resolve(true);
        default:
          throw new Error(command);
      }
    });
    await expect(
      tauriOrganization.generate(scope, false, undefined, undefined, [
        scope.scopeId,
      ]),
    ).resolves.toBe(receipt);
  },
);
