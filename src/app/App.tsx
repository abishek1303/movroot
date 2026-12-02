import { LibraryScreen } from "../features/library/ui/LibraryScreen";
import {
  releaseSpendingLimit,
  workflowExclusions,
  tauriLibrary,
} from "../infrastructure/persistence/tauri-library";
import { KeyOnboarding } from "../features/inference/ui/KeyOnboarding";
import { createLibraryIngestion } from "../features/library/application/ingestion";
import { SearchScreen } from "../features/search/ui/SearchScreen";
import { createSearch } from "../features/search/application/search";
import { createTauriSearch } from "../infrastructure/inference/tauri-search";
import { ArrowLeft, Database, Palette } from "lucide-react";
import type { ImageMode } from "../features/file-analysis/application/contracts";
import { fileAnalysisPolicy } from "../features/file-analysis/application/run";
import { tauriExecution } from "../infrastructure/device/tauri-execution";
import { useExecution } from "../features/organization/ui/useExecution";
import type { OrganizationIntent } from "../features/history/application/history";
import { tauriOrganization } from "../infrastructure/inference/tauri-organization";
import { tauriFileAnalysisPersistence } from "../infrastructure/persistence/tauri-file-analysis-persistence";
import { useInterfaceMotion } from "../components/motion/useInterfaceMotion";
import { AppearanceSegments } from "./AppearanceSegments";
import { gsap, useGSAP } from "../components/motion/engine";
import { accentNames, loadAppearance, saveAppearance } from "./appearance";
import model from "../../fixtures/file-semantic-v1.json";
import { useCallback, useEffect, useRef, useState } from "react";
import { createFileAnalysis } from "../features/file-analysis/application/run";
import { tauriFileAnalysisRun } from "../infrastructure/inference/tauri-file-analysis-run";
import { InferencePanel } from "../features/inference/ui/InferencePanel";
import type { InferenceProvider } from "../features/inference/application/provider";
import { createMuseConnection } from "../infrastructure/inference/tauri-muse-transport";
import { DiscoveryScreen } from "../features/discovery/ui/DiscoveryScreen";
import { HistoryScreen } from "../features/history/ui/HistoryScreen";
import { tauriHistory } from "../infrastructure/persistence/tauri-history";
import { tauriDevice } from "../infrastructure/device/tauri-device";

import type { Appearance } from "./appearance";

const muse = createMuseConnection();
const fileAnalysis = createFileAnalysis(
  tauriFileAnalysisRun,
  tauriFileAnalysisPersistence,
);
const developmentProvider = import.meta.env.DEV
  ? import("../infrastructure/inference/muse-ember").then(
      ({ createMuseEmber }) => createMuseEmber(muse.send),
    )
  : undefined;
const search = createSearch(createTauriSearch(muse));
const ingestLibrary = createLibraryIngestion(tauriDevice, fileAnalysis);
const tabs = ["organize", "search", "library", "history"] as const;

const imageSubmissionKey = "movroot.analysis.image-submission.v1";

function loadImageMode(): ImageMode {
  try {
    return window.localStorage.getItem(imageSubmissionKey) === "original"
      ? "original"
      : "prepared";
  } catch {
    return "prepared";
  }
}

export function App() {
  const [keySetupComplete, setKeySetupComplete] = useState(false);
  const completeKeySetup = useCallback(() => setKeySetupComplete(true), []);
  const [provider, setProvider] = useState<InferenceProvider>();
  useEffect(() => {
    let current = true;
    void developmentProvider
      ?.then((value) => {
        if (current) setProvider(value);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, []);
  const [imageMode] = useState(loadImageMode);
  const [budget, setBudget] = useState<number>(
    import.meta.env.DEV ? fileAnalysisPolicy.defaultBudget : 0,
  );
  const [budgetError, setBudgetError] = useState("");
  const [limitDraft, setLimitDraft] = useState("");
  const [savedLimit, setSavedLimit] = useState("");
  useEffect(() => {
    let current = true;
    void releaseSpendingLimit()
      .then((value) => {
        if (current) {
          setBudget(value);
          const limit = value ? String(value / 1_000_000_000) : "";
          setLimitDraft(limit);
          setSavedLimit(limit);
        }
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, []);

  async function saveLimit() {
    const value = Number(limitDraft);
    const nanos = Math.round(value * 1_000_000_000);
    if (
      !Number.isSafeInteger(nanos) ||
      value < 0 ||
      (value > 0 && nanos === 0)
    ) {
      setBudgetError("Enter a valid USD amount or leave the field blank.");
      return;
    }
    try {
      const saved = await releaseSpendingLimit(nanos);
      setBudget(saved);
      const limit = saved ? String(saved / 1_000_000_000) : "";
      setLimitDraft((draft) => (draft === limitDraft ? limit : draft));
      setSavedLimit(limit);
      setBudgetError(
        nanos ? "Spending limit saved." : "Spending limit removed.",
      );
    } catch {
      setBudgetError("Could not save the spending limit.");
    }
  }

  const sourceOperation = useRef(false);
  function beginSourceOperation() {
    if (sourceOperation.current) return undefined;
    sourceOperation.current = true;
    return () => {
      sourceOperation.current = false;
    };
  }

  const filesystem = useExecution(tauriExecution);
  const picker = useRef<{
    open(organization: OrganizationIntent): void;
  }>(null);
  const [historyRevision, setHistoryRevision] = useState(0);
  const [tab, setTab] = useState<(typeof tabs)[number]>("organize");
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [appearance, setAppearance] = useState(() =>
    loadAppearance({ getItem: (key) => window.localStorage.getItem(key) }),
  );
  const [systemReduced, setSystemReduced] = useState(
    () =>
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
  useEffect(() => {
    const preference = window.matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setSystemReduced(preference.matches);
    preference.addEventListener("change", update);
    update();
    return () => preference.removeEventListener("change", update);
  }, []);
  const [storageError, setStorageError] = useState(false);
  const shell = useRef<HTMLDivElement>(null);
  const header = useRef<HTMLElement>(null);
  const settingsButton = useRef<HTMLButtonElement>(null);
  const settingsPanel = useRef<HTMLElement>(null);

  useEffect(() => {
    if (settingsOpen) settingsPanel.current?.focus();
  }, [settingsOpen]);

  const motionEnabled = appearance.motion !== "reduced" && !systemReduced;
  useInterfaceMotion(shell, motionEnabled);
  const wasSettingsOpen = useRef(false);
  useGSAP(
    () => {
      const opening = settingsOpen && !wasSettingsOpen.current;
      wasSettingsOpen.current = settingsOpen;
      if (opening && motionEnabled)
        gsap.from(".settings-heading, .settings-section", {
          opacity: 0.6,
          y: 8,
          duration: 0.25,
          stagger: 0.035,
          ease: "power2.out",
          clearProps: "transform,opacity",
        });
    },
    {
      scope: settingsPanel,
      dependencies: [settingsOpen, motionEnabled],
      revertOnUpdate: true,
    },
  );
  const lastAccent = useRef(appearance.accent);
  useGSAP(
    () => {
      const changed = lastAccent.current !== appearance.accent;
      lastAccent.current = appearance.accent;
      if (settingsOpen && motionEnabled && changed)
        gsap.from(".settings-swatch-ring", {
          scale: 0.8,
          opacity: 0.5,
          duration: 0.24,
          ease: "power2.out",
          clearProps: "transform,opacity",
        });
    },
    {
      scope: settingsPanel,
      dependencies: [settingsOpen, motionEnabled, appearance.accent],
      revertOnUpdate: true,
    },
  );
  const lastTab = useRef(tab);
  useGSAP(
    () => {
      const previous = lastTab.current;
      lastTab.current = tab;
      if (motionEnabled && previous !== tab) {
        gsap.fromTo(
          ".nav-indicator",
          { xPercent: 100 * (tabs.indexOf(previous) - tabs.indexOf(tab)) },
          {
            xPercent: 0,
            duration: 0.22,
            ease: "power2.out",
            clearProps: "transform",
          },
        );
      }
    },
    { scope: header, dependencies: [tab, motionEnabled], revertOnUpdate: true },
  );
  useGSAP(
    () => {
      if (motionEnabled && shell.current) {
        const scene = [
          ...shell.current.querySelectorAll("[data-motion-scene]"),
        ].filter((element) => element.getClientRects().length);
        if (scene.length)
          gsap.from(scene, {
            opacity: 0.8,
            duration: 0.22,
            ease: "power2.out",
          });
      }
    },
    {
      scope: shell,
      dependencies: [appearance.mode, appearance.accent, motionEnabled],
      revertOnUpdate: true,
    },
  );

  function closeSettings() {
    setSettingsOpen(false);
    settingsButton.current?.focus();
  }

  function switchTab(value: typeof tab) {
    setSettingsOpen(false);
    setTab(value);
  }

  function changeAppearance(value: Appearance) {
    setAppearance(value);
    setStorageError(
      !saveAppearance(
        { setItem: (key, value) => window.localStorage.setItem(key, value) },
        value,
      ),
    );
  }

  return (
    <div
      className="app-shell"
      ref={shell}
      data-mode={appearance.mode}
      data-accent={appearance.accent}
      data-motion={appearance.motion}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !event.defaultPrevented && settingsOpen) {
          event.preventDefault();
          closeSettings();
        }
      }}
    >
      <header className="app-header" ref={header}>
        <h1>
          <svg aria-hidden="true" viewBox="0 0 24 24">
            <path d="M12 22V2M12 12l-7-6M12 16l7-6M12 19l-8-5M17 17l4-3" />
          </svg>{" "}
          Movroot
        </h1>
        <nav
          className="app-nav"
          aria-label="Workspace"
          data-tab={tab}
          data-settings-open={settingsOpen}
        >
          <span className="nav-indicator" aria-hidden="true" />
          {tabs.map((value) => (
            <button
              key={value}
              type="button"
              data-active={tab === value}
              aria-current={!settingsOpen && tab === value ? "page" : undefined}
              onClick={() => switchTab(value)}
            >
              {value[0].toUpperCase() + value.slice(1)}
            </button>
          ))}
        </nav>
        <div className="header-controls">
          <button
            type="button"
            aria-expanded={settingsOpen}
            aria-controls={settingsOpen ? "settings-panel" : undefined}
            ref={settingsButton}
            title="Settings"
            aria-label="Settings"
            onClick={() =>
              settingsOpen ? closeSettings() : setSettingsOpen(true)
            }
          >
            <svg aria-hidden="true" viewBox="0 0 24 24">
              <path d="m10 3-.5 3-2 .9-2.6-1.6L3 8.6l2.2 2.1v2.6L3 15.4l1.9 3.3 2.6-1.6 2 .9.5 3h4l.5-3 2-.9 2.6 1.6 1.9-3.3-2.2-2.1v-2.6L21 8.6l-1.9-3.3-2.6 1.6-2-.9-.5-3Z" />
              <circle cx="12" cy="12" r="3" />
            </svg>
          </button>
        </div>
      </header>
      <KeyOnboarding
        credentials={muse.credentials}
        onComplete={completeKeySetup}
      />
      <main className="app-content">
        {settingsOpen && (
          <section
            id="settings-panel"
            className="settings-screen"
            ref={settingsPanel}
            tabIndex={-1}
            aria-labelledby="settings-title"
          >
            <div className="settings-heading">
              <button
                className="settings-back"
                type="button"
                onClick={closeSettings}
                aria-label="Back"
              >
                <ArrowLeft aria-hidden="true" />
                Back
              </button>
              <h2 id="settings-title">Settings</h2>
            </div>
            <div className="settings-body">
              <InferencePanel
                provider={provider}
                model={model.model}
                credentials={muse.credentials}
                visible
                diagnostics={
                  import.meta.env.DEV &&
                  new URLSearchParams(window.location.search).has("diagnostics")
                }
              />
              <form
                className="settings-section"
                aria-labelledby="settings-spending-title"
                onSubmit={(event) => {
                  event.preventDefault();
                  if (limitDraft !== savedLimit) void saveLimit();
                }}
              >
                <h3 id="settings-spending-title">
                  <Database aria-hidden="true" />
                  AI Spending
                </h3>
                <div className="settings-fields">
                  <label className="appearance-label" htmlFor="spending-limit">
                    Spending limit (USD)
                  </label>
                  <input
                    id="spending-limit"
                    type="number"
                    min="0"
                    step="any"
                    placeholder="No limit"
                    aria-describedby={
                      limitDraft !== savedLimit ? "spending-note" : undefined
                    }
                    value={limitDraft}
                    onChange={(event) => {
                      setLimitDraft(event.target.value);
                      setBudgetError("");
                    }}
                  />
                  {limitDraft !== savedLimit && (
                    <div className="settings-field-note">
                      <button type="submit">Save limit</button>
                      <small id="spending-note">
                        Includes recorded usage estimates and outstanding
                        requests across launches.
                      </small>
                    </div>
                  )}
                  {budgetError && (
                    <p className="settings-field-note" role="status">
                      {budgetError}
                    </p>
                  )}
                </div>
              </form>
              <section
                className="settings-section"
                aria-labelledby="settings-appearance-title"
              >
                <h3 id="settings-appearance-title">
                  <Palette aria-hidden="true" />
                  Appearance
                </h3>
                <div className="settings-fields">
                  <span className="appearance-label">Theme</span>
                  <AppearanceSegments
                    label="Appearance mode"
                    value={appearance.mode}
                    motion={motionEnabled}
                    onChange={(mode) =>
                      changeAppearance({ ...appearance, mode })
                    }
                    options={[
                      { value: "system", label: "System", icon: "system" },
                      { value: "light", label: "Light", icon: "light" },
                      { value: "dark", label: "Dark", icon: "dark" },
                    ]}
                  />
                  <span className="appearance-label">Accent color</span>
                  <div
                    className="accent-swatches"
                    role="group"
                    aria-label="Accent color"
                  >
                    {accentNames.map((accent) => (
                      <button
                        type="button"
                        key={accent}
                        className="accent-swatch"
                        data-swatch={accent}
                        title={accent[0].toUpperCase() + accent.slice(1)}
                        aria-label={accent[0].toUpperCase() + accent.slice(1)}
                        aria-pressed={appearance.accent === accent}
                        onClick={() =>
                          changeAppearance({ ...appearance, accent })
                        }
                      >
                        {appearance.accent === accent && (
                          <span
                            className="settings-swatch-ring"
                            aria-hidden="true"
                          />
                        )}
                      </button>
                    ))}
                  </div>
                  <label className="appearance-label" htmlFor="reduce-motion">
                    Reduce motion
                  </label>
                  <input
                    id="reduce-motion"
                    className="settings-switch"
                    type="checkbox"
                    role="switch"
                    checked={appearance.motion === "reduced"}
                    onChange={(event) =>
                      changeAppearance({
                        ...appearance,
                        motion: event.target.checked ? "reduced" : "system",
                      })
                    }
                  />
                  {storageError && (
                    <p className="settings-field-note" role="status">
                      Appearance changes could not be saved.
                    </p>
                  )}
                </div>
              </section>
            </div>
          </section>
        )}
        <div className="workspace" hidden={settingsOpen || tab !== "organize"}>
          <DiscoveryScreen
            pickerRef={picker}
            device={tauriDevice}
            analysis={fileAnalysis}
            configuredImageMode={imageMode}
            budget={budget}
            onBudgetChange={import.meta.env.DEV ? setBudget : undefined}
            onRegisterSource={tauriLibrary.register}
            workflowExclusions={workflowExclusions}
            organization={tauriOrganization}
            filesystem={filesystem}
            onHistoryChange={() =>
              setHistoryRevision((revision) => revision + 1)
            }
            onBackToHistory={() => setTab("history")}
            onConfigure={() => setSettingsOpen(true)}
            motionEnabled={tab === "organize" && !settingsOpen && motionEnabled}
          />
        </div>
        <div className="search-view" hidden={settingsOpen || tab !== "search"}>
          <SearchScreen
            active={tab === "search" && !settingsOpen}
            motionEnabled={motionEnabled}
            search={search}
            catalogRevision={historyRevision}
            allowance={budget}
            onAddContext={() => switchTab("library")}
            onConfigure={() => setSettingsOpen(true)}
          />
        </div>
        <div
          className="library-view"
          hidden={settingsOpen || tab !== "library"}
        >
          <LibraryScreen
            active={tab === "library" && !settingsOpen}
            automaticSync={keySetupComplete && tab !== "organize"}
            port={tauriLibrary}
            beginOperation={beginSourceOperation}
            revision={historyRevision}
            onChange={() => setHistoryRevision((revision) => revision + 1)}
            allowance={budget}
            motion={motionEnabled}
            pick={async (files, workspace) => {
              const result = await tauriDevice.selectScope(
                workspace,
                files,
                true,
              );
              if (!result.ok) throw new Error(result.error);
              return result.value.status === "selected"
                ? result.value.scope
                : undefined;
            }}
            ingest={(scope, files, signal, progress, register) =>
              ingestLibrary(
                scope,
                files,
                imageMode,
                budget,
                signal,
                progress,
                register ? tauriLibrary.register : undefined,
                true,
              )
            }
          />
        </div>
        {tab === "history" && (
          <div hidden={settingsOpen}>
            <HistoryScreen
              refreshKey={`${historyRevision}/${filesystem.status?.phase ?? ""}`}
              repository={tauriHistory}
              motionEnabled={motionEnabled && !settingsOpen}
              reopenOrganization={(intent) => {
                setTab("organize");
                picker.current?.open(intent);
              }}
            />
          </div>
        )}
      </main>
    </div>
  );
}
