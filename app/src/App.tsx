import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button-clean";
import { SegmentedControl } from "@/components/ui/segmented-control-clean";
import { Approvals } from "./Approvals";
import "./App.css";

type Rule = { command: string; folder: string | null };

type Status = {
  realHelper: string | null;
  shellReady: boolean;
  shellError: string | null;
  guiReady: boolean | null;
  muted: Rule[];
  gitFolders: string[];
  configError: string | null;
};

type Action = "install" | "uninstall" | "test" | "mute";
type Result = { action: Action; error: boolean; lines: string[] };

const SHELLS = ["zsh", "bash", "fish"];

/** Common commands that ask for a touch, to sign or to connect. */
const SUGGESTIONS = ["git commit", "git push", "git pull", "git fetch", "git rebase", "git tag", "ssh"];

const PICK = "\0pick";

export default function App() {
  const [status, setStatus] = useState<Status | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [shell, setShell] = useState<string | null>(null);
  const [busy, setBusy] = useState<Action | null>(null);
  const [result, setResult] = useState<Result | null>(null);
  const [command, setCommand] = useState("");
  const [folder, setFolder] = useState<string | null>(null);
  const [tab, setTab] = useState<"notices" | "approvals">("notices");

  const refresh = useCallback(async () => {
    try {
      setStatus(await invoke<Status>("status", { shell }));
      setLoadError(null);
    } catch (e) {
      setLoadError(String(e));
    }
  }, [shell]);

  // Setup can also change from a terminal, so check again on return.
  useEffect(() => {
    void refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);

  const run = async (action: Action, work: () => Promise<string[]>) => {
    setBusy(action);
    setResult(null);
    let ok = true;
    try {
      const lines = await work();
      if (lines.length > 0) setResult({ action, error: false, lines });
    } catch (e) {
      ok = false;
      setResult({ action, error: true, lines: [String(e)] });
    }
    await refresh();
    setBusy(null);
    return ok;
  };

  const setMuted = (rule: Rule, muted: boolean) =>
    run("mute", async () => {
      await invoke("set_muted", { ...rule, muted });
      return [];
    });

  const chooseFolder = (value: string) => {
    if (value !== PICK) {
      setFolder(value || null);
      return;
    }
    void run("mute", async () => {
      const picked = await invoke<string | null>("pick_folder");
      if (picked) setFolder(picked);
      return [];
    });
  };

  const addRule = async (event: FormEvent) => {
    event.preventDefault();
    if (command.trim() && (await setMuted({ command, folder }, true))) setCommand("");
  };

  if (!status) {
    return (
      <main className="page" aria-busy={!loadError}>
        <h1>yk-nudge</h1>
        {loadError ? (
          <div role="alert">
            <p className="error">Cannot check the setup: {loadError}</p>
            <Button variant="secondary" onClick={refresh}>
              Try again
            </Button>
          </div>
        ) : (
          <p className="lead">Checking the setup…</p>
        )}
      </main>
    );
  }

  const ready = status.shellReady && status.guiReady !== false;
  const partlyInstalled = status.shellReady || status.guiReady === true;
  const setupResult = result && result.action !== "mute" ? result : null;
  const muteError = result?.action === "mute" ? result : null;

  const folders = [
    ...new Set([...status.gitFolders, ...status.muted.map((r) => r.folder), folder]),
  ].filter((f) => f !== null);
  const suggestions = SUGGESTIONS.filter(
    (s) => !status.muted.some((r) => r.command === s && (r.folder === null || r.folder === folder)),
  );

  return (
    <main className="page">
      <header>
        <h1>yk-nudge</h1>
        <p className="lead">Shows a notice when a security key is waiting for your touch.</p>
      </header>

      <SegmentedControl
        kind="tabs"
        aria-label="Settings"
        value={tab}
        onChange={setTab}
        options={[
          { value: "notices", label: "Notices", controls: "notices-panel" },
          { value: "approvals", label: "Approvals", controls: "approvals-panel" },
        ]}
      />

      <div id="notices-panel" className="panel" role="tabpanel" aria-label="Notices" hidden={tab !== "notices"}>
        <section aria-labelledby="setup-title">
          <h2 id="setup-title">Setup</h2>
          <div className="card">
            <ul className="rows">
              <StatusRow
                label="OpenSSH security key helper"
                ok={status.realHelper !== null}
                detail={status.realHelper ?? "Not found. Install OpenSSH with FIDO support."}
              />
              <StatusRow
                label="Terminal"
                ok={status.shellReady}
                detail={
                  status.shellError
                    ? "Your default shell is not supported or could not be detected. Choose one below."
                    : status.shellReady
                      ? "Set in your shell startup file"
                      : "Commands you run in a terminal show no notice"
                }
              />
              {status.guiReady !== null && (
                <StatusRow
                  label="Desktop apps"
                  ok={status.guiReady}
                  detail={
                    status.guiReady
                      ? "Set for IDEs and git clients"
                      : "IDEs and git clients opened from the Dock show no notice"
                  }
                />
              )}
            </ul>
            <div className="actions">
              <label className="shell">
                Shell
                <select
                  value={shell ?? ""}
                  disabled={busy !== null}
                  onChange={(e) => setShell(e.target.value || null)}
                >
                  <option value="">Default</option>
                  {SHELLS.map((s) => (
                    <option key={s}>{s}</option>
                  ))}
                </select>
              </label>
              {partlyInstalled && (
                <Button
                  variant="ghost"
                  loading={busy === "uninstall"}
                  disabled={busy !== null && busy !== "uninstall"}
                  onClick={() => run("uninstall", () => invoke<string[]>("uninstall", { shell }))}
                >
                  Remove setup
                </Button>
              )}
              <Button
                variant="secondary"
                loading={busy === "test"}
                disabled={busy !== null && busy !== "test"}
                onClick={() =>
                  run("test", async () => {
                    await invoke("test_notice");
                    return [];
                  })
                }
              >
                Show test notice
              </Button>
              {!ready && (
                <Button
                  loading={busy === "install"}
                  disabled={busy !== null && busy !== "install"}
                  onClick={() => run("install", () => invoke<string[]>("install", { shell }))}
                >
                  Set up
                </Button>
              )}
            </div>
          </div>
          <div aria-live="polite">
            {setupResult && (
              <ul className={setupResult.error ? "result error" : "result"}>
                {setupResult.lines.map((line) => (
                  <li key={line}>{line}</li>
                ))}
              </ul>
            )}
          </div>
        </section>

        <section aria-labelledby="mute-title">
          <h2 id="mute-title">Muted commands</h2>
          <p className="hint" id="mute-hint">
            These commands show no notice, but the key still waits for a touch. <code>git</code> covers
            every git command, <code>git commit</code> only commits. A folder includes everything below it.
          </p>
          <div className="card">
            {status.configError ? (
              <p className="empty error" role="alert">
                The settings file is ignored until it is fixed: {status.configError}
              </p>
            ) : (
              <>
                {status.muted.length === 0 ? (
                  <p className="empty">Every command shows the notice.</p>
                ) : (
                  <ul className="rows">
                    {status.muted.map((rule) => (
                      <li key={`${rule.folder}\0${rule.command}`} className="row">
                        <div className="row-text">
                          <code>{rule.command}</code>
                          <span className="row-detail">
                            {rule.folder ? `Only in ${rule.folder}` : "Everywhere"}
                          </span>
                        </div>
                        <Button
                          variant="ghost"
                          size="sm"
                          aria-label={`Unmute ${rule.command} ${rule.folder ? `in ${rule.folder}` : "everywhere"}`}
                          disabled={busy !== null}
                          onClick={() => setMuted(rule, false)}
                        >
                          Unmute
                        </Button>
                      </li>
                    ))}
                  </ul>
                )}
                <form className="actions" onSubmit={addRule}>
                  <label className="scope">
                    Mute in
                    <select
                      value={folder ?? ""}
                      disabled={busy !== null}
                      onChange={(e) => chooseFolder(e.target.value)}
                    >
                      <option value="">Everywhere</option>
                      {folders.map((f) => (
                        <option key={f}>{f}</option>
                      ))}
                      <option value={PICK}>Choose folder…</option>
                    </select>
                  </label>
                  {suggestions.length > 0 && (
                    <ul className="suggestions" aria-label="Suggested commands">
                      {suggestions.map((s) => (
                        <li key={s}>
                          <Button
                            type="button"
                            variant="secondary"
                            size="sm"
                            aria-label={`Mute ${s} ${folder ? `in ${folder}` : "everywhere"}`}
                            disabled={busy !== null}
                            onClick={() => setMuted({ command: s, folder }, true)}
                          >
                            {s}
                          </Button>
                        </li>
                      ))}
                    </ul>
                  )}
                  <input
                    aria-label="Command to mute"
                    aria-describedby="mute-hint"
                    placeholder="Another command"
                    autoCapitalize="off"
                    autoCorrect="off"
                    spellCheck={false}
                    value={command}
                    onChange={(e) => setCommand(e.target.value)}
                  />
                  <Button type="submit" variant="secondary" disabled={busy !== null || !command.trim()}>
                    Mute
                  </Button>
                </form>
              </>
            )}
          </div>
          <div aria-live="polite">
            {muteError && <p className="result error">{muteError.lines.join(" ")}</p>}
          </div>
        </section>
      </div>

      <div id="approvals-panel" className="panel" role="tabpanel" aria-label="Approvals" hidden={tab !== "approvals"}>
        <Approvals />
      </div>
    </main>
  );
}

function StatusRow({ label, ok, detail }: { label: string; ok: boolean; detail: string }) {
  return (
    <li className="row">
      <div className="row-text">
        <span className="row-label">{label}</span>
        <span className="row-detail" title={detail}>
          {detail}
        </span>
      </div>
      <span className={ok ? "state ok" : "state"}>{ok ? "Ready" : "Not set up"}</span>
    </li>
  );
}
