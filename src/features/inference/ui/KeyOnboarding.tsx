import { useEffect, useRef, useState } from "react";
import type { CredentialSettings } from "../application/provider";
import { explainCredentialFailure } from "./InferencePanel";

export function KeyOnboarding({
  credentials,
}: {
  credentials: CredentialSettings;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const key = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [reveal, setReveal] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  useEffect(() => {
    let cancelled = false;
    let timer: number | undefined;
    async function check(attempts: number) {
      const result = await credentials.status();
      if (cancelled) return;
      if (result.ok) setOpen(result.value.source === "missing");
      else if (attempts && ["staleSession", "busy"].includes(result.error.code))
        timer = window.setTimeout(() => void check(attempts - 1), 100);
      else if (result.error.code === "credentialStore") {
        setMessage(explainCredentialFailure(result.error));
        setOpen(true);
      }
    }
    void check(10);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [credentials]);

  useEffect(() => {
    const element = dialog.current;
    if (!open || !element) return;
    element.showModal();
    return () => element.close();
  }, [open]);

  async function save() {
    const draft = key.current?.value.trim();
    if (!draft || busy) return;
    setBusy(true);
    setReveal(false);
    setMessage("");
    try {
      const status = await credentials.status();
      const result = status.ok ? await credentials.save(draft) : status;
      if (result.ok) setOpen(false);
      else setMessage(explainCredentialFailure(result.error));
    } finally {
      setBusy(false);
    }
  }

  if (!open) return null;
  return (
    <dialog
      className="workflow-dialog"
      ref={dialog}
      aria-labelledby="onboarding-title"
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) setOpen(false);
      }}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <h2 id="onboarding-title">Connect Meta Model API</h2>
        <p>
          Connect your own API key to analyze files and ask Movroot questions.
        </p>
        <div className="credential-form">
          <div className="key-controls">
            <label htmlFor="onboarding-key">API key</label>
            <input
              id="onboarding-key"
              ref={key}
              required
              maxLength={1024}
              type={reveal ? "text" : "password"}
              spellCheck={false}
              autoComplete="new-password"
              disabled={busy}
              autoFocus
            />
            <button
              type="button"
              onClick={() => setReveal(!reveal)}
              disabled={busy}
            >
              {reveal ? "Hide key" : "Show key"}
            </button>
          </div>
        </div>
        <p role="status">{busy ? "Validating connection…" : message}</p>
        <div className="folder-toolbar">
          <button
            type="button"
            onClick={async () => {
              const result = await credentials.openDashboard();
              if (!result.ok)
                setMessage(
                  "Open dev.meta.ai in your browser to create an API key.",
                );
            }}
          >
            Get an API key
          </button>
          <button type="button" onClick={() => setOpen(false)} disabled={busy}>
            Use offline
          </button>
          <button type="submit" className="primary" disabled={busy}>
            Validate and save
          </button>
        </div>
      </form>
    </dialog>
  );
}
