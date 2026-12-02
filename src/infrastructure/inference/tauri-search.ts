import { invoke } from "@tauri-apps/api/core";
import { deviceErrorSchema } from "../../features/discovery/application/contracts";
import {
  answerSchema,
  workspacesSchema,
  type SearchPort,
} from "../../features/search/application/search";
import type { createMuseConnection } from "./tauri-muse-transport";
import { failureSchema } from "../../features/inference/application/contracts";

function normalize(error: unknown) {
  const result = failureSchema.safeParse(error);
  return result.success ? result.data : { code: "transportError" as const };
}

export function createTauriSearch(
  muse: ReturnType<typeof createMuseConnection>,
): SearchPort {
  return {
    async workspaces() {
      try {
        return {
          ok: true,
          value: workspacesSchema.parse(await invoke("search_workspaces")),
        };
      } catch (error) {
        return { ok: false, error: normalize(error) };
      }
    },
    async ask(question, workspace, signal, allowance) {
      if (!muse.session()) {
        const status = await muse.credentials.status();
        if (!status.ok) return status;
      }
      if (signal.aborted) return { ok: false, error: { code: "cancelled" } };
      const binding = muse.nextRequest();
      if (!binding) return { ok: false, error: { code: "staleSession" } };
      const cancel = () => {
        void invoke("cancel_muse_ember_inference", binding).catch(
          () => undefined,
        );
      };
      signal.addEventListener("abort", cancel, { once: true });
      try {
        const response = answerSchema.safeParse(
          await invoke("ask_movroot", {
            request: { ...binding, workspace, question, allowance },
          }),
        );
        return response.success
          ? { ok: true, value: response.data }
          : { ok: false, error: { code: "invalidResponse" } };
      } catch (error) {
        return { ok: false, error: normalize(error) };
      } finally {
        signal.removeEventListener("abort", cancel);
      }
    },
    async file({ id, version, result }, action) {
      try {
        const bytes = await invoke<ArrayBuffer>("search_file_action", {
          request: { id, version, result, action },
        });
        if (
          !(bytes instanceof ArrayBuffer) ||
          bytes.byteLength > 2 * 1024 * 1024
        )
          return { ok: false, error: "transportError" };
        return { ok: true, value: new Uint8Array(bytes) };
      } catch (error) {
        const parsed = deviceErrorSchema.safeParse(error);
        return {
          ok: false,
          error: parsed.success ? parsed.data : "transportError",
        };
      }
    },
  };
}
