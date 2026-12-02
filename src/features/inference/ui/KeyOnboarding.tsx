import { Eye, EyeOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Failure } from "../application/contracts";
import type { CredentialSettings } from "../application/provider";
import { explainCredentialFailure } from "./InferencePanel";

const retryDelay = 100;
const retryLimit = 10;

function canRetry(error: Failure) {
  return error.code === "busy" || error.code === "staleSession";
}

export function KeyOnboarding({
  credentials,
  onComplete,
}: {
  credentials: CredentialSettings;
  onComplete(): void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const key = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [showKey, setShowKey] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  useEffect(() => {
    let cancelled = false;
    let timer: number | undefined;
    async function check(attempts: number) {
      const result = await credentials.status();
      if (cancelled) return;
      if (result.ok) {
        if (result.value.source === "missing") setOpen(true);
        else onComplete();
      } else if (attempts && canRetry(result.error)) {
        timer = window.setTimeout(() => void check(attempts - 1), retryDelay);
      } else if (result.error.code === "credentialStore") {
        setMessage(explainCredentialFailure(result.error));
        setOpen(true);
      } else {
        onComplete();
      }
    }
    void check(retryLimit);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [credentials, onComplete]);

  useEffect(() => {
    const element = dialog.current;
    if (!open || !element) return;
    element.showModal();
    return () => element.close();
  }, [open]);

  async function save() {
    const draft = key.current?.value.trim();
    if (!draft || busy) return;
    setShowKey(false);
    setBusy(true);
    setMessage("");
    try {
      for (let attempt = 0; ; attempt++) {
        const status = await credentials.status();
        const result = status.ok ? await credentials.save(draft) : status;
        if (result.ok) {
          setOpen(false);
          onComplete();
          break;
        }
        if (attempt === retryLimit || !canRetry(result.error)) {
          setMessage(explainCredentialFailure(result.error));
          break;
        }
        await new Promise((resolve) => window.setTimeout(resolve, retryDelay));
      }
    } finally {
      setBusy(false);
    }
  }

  if (!open) return null;
  return (
    <dialog
      className="workflow-dialog key-onboarding"
      ref={dialog}
      aria-labelledby="onboarding-title"
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) {
          setShowKey(false);
          setOpen(false);
          onComplete();
        }
      }}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <h2 id="onboarding-title">
          <label htmlFor="onboarding-key">Meta Muse Ember API key</label>
        </h2>
        <div className="key-onboarding-field">
          <input
            id="onboarding-key"
            ref={key}
            required
            maxLength={1024}
            type={showKey ? "text" : "password"}
            spellCheck={false}
            autoCapitalize="none"
            autoCorrect="off"
            autoComplete="new-password"
            disabled={busy}
            autoFocus
          />
          <button
            type="button"
            className="provider-icon"
            aria-label={showKey ? "Hide key" : "Show key"}
            aria-controls="onboarding-key"
            title={showKey ? "Hide key" : "Show key"}
            onClick={() => setShowKey(!showKey)}
            disabled={busy}
          >
            {showKey ? <EyeOff aria-hidden /> : <Eye aria-hidden />}
          </button>
        </div>
        <p role="status">{busy ? "Validating connection…" : message}</p>
        <button type="submit" className="primary" disabled={busy}>
          Save key
        </button>
      </form>
    </dialog>
  );
}
