import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button-clean";
import { SegmentedControl } from "@/components/ui/segmented-control-clean";

type Decision = "allow" | "touch" | "block";
type Preset = "internal" | "external" | "strict";
type Rule = { pattern: string; preset: Preset; overrides: Record<string, Decision> };

type State = {
  key: string | null;
  keys: string[];
  rules: Rule[];
  actions: { name: string; label: string }[];
  presets: Record<Preset, Record<string, Decision>>;
  configError: string | null;
};

type Owner = { pattern: string; reason: string; clones: number };

type Checked = {
  decision: Decision;
  findings: { command: string; action: string; repo: string | null; decision: Decision; reason: string }[];
};

const PRESETS: { value: Preset; label: string }[] = [
  { value: "internal", label: "Internal" },
  { value: "external", label: "External" },
  { value: "strict", label: "Strict" },
];

const DECISIONS: { value: Decision; label: string }[] = [
  { value: "allow", label: "Allow" },
  { value: "touch", label: "Touch" },
  { value: "block", label: "Block" },
];

const OUTCOME: Record<Decision, string> = {
  allow: "Runs without a touch",
  touch: "Needs a touch",
  block: "Blocked",
};

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

export function Approvals() {
  const [state, setState] = useState<State | null>(null);
  // The rules being edited, or null while they match the settings file.
  const [draft, setDraft] = useState<Rule[] | null>(null);
  const [owners, setOwners] = useState<Owner[] | null>(null);
  const [ownersError, setOwnersError] = useState<string | null>(null);
  const [busy, setBusy] = useState<"save" | "key" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pattern, setPattern] = useState("");

  const refresh = useCallback(async () => {
    try {
      setState(await invoke<State>("approvals"));
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);

  useEffect(() => {
    invoke<Owner[]>("suggest_owners").then(setOwners, (e) => setOwnersError(String(e)));
  }, []);

  if (!state) {
    return error ? (
      <p className="error" role="alert">
        Cannot read the approval rules: {error}
      </p>
    ) : (
      <p className="lead">Reading the approval rules…</p>
    );
  }

  if (state.configError) {
    return (
      <p className="error" role="alert">
        Every change needs a touch until the settings file is fixed: {state.configError}
      </p>
    );
  }

  const rules = draft ?? state.rules;
  const run = async (what: "save" | "key", work: () => Promise<void>) => {
    setBusy(what);
    setError(null);
    try {
      await work();
      if (what === "save") setDraft(null);
    } catch (e) {
      setError(String(e));
    }
    await refresh();
    setBusy(null);
  };

  const change = (at: number, rule: Rule | null) =>
    setDraft(rules.flatMap((r, i) => (i !== at ? [r] : rule ? [rule] : [])));

  const add = (name: string, preset: Preset) => {
    if (!/^[\w.-]+\/(\*|[\w.-]+)$/.test(name)) {
      setError(`${name} is not a repository. Write owner/* or owner/name.`);
      return false;
    }
    if (rules.some((r) => same(r.pattern, name))) {
      setError(`${name} already has a rule.`);
      return false;
    }
    setError(null);
    setDraft([...rules, { pattern: name, preset, overrides: {} }]);
    return true;
  };

  const addTyped = (event: FormEvent) => {
    event.preventDefault();
    if (add(pattern.trim(), "internal")) setPattern("");
  };

  const open = (owners ?? []).filter((o) => !rules.some((r) => same(r.pattern, o.pattern)));
  const likely = open.filter((o, i) => o.clones > 0 || (i === 0 && o === owners?.[0]));
  const others = open.filter((o) => !likely.includes(o));
  const locked = busy !== null || !state.key;

  return (
    <>
      <p className="hint">
        Decide which commands of coding agents need your touch. The rules are not connected to any
        agent yet, so for now you can set them up and try them out.
      </p>

      <section aria-labelledby="key-title">
        <h2 id="key-title">Approval key</h2>
        <div className="card">
          <div className="row only">
            <div className="row-text">
              <span className="row-label">Security key</span>
              <span className="row-detail">
                {state.keys.length === 0 && !state.key
                  ? "No security key (sk-) public key found in ~/.ssh"
                  : state.key
                    ? "Changing the key needs a touch of the current one"
                    : "Choose a key first. Rules that allow more need its touch."}
              </span>
            </div>
            <select
              aria-label="Security key"
              value={state.key ?? ""}
              disabled={busy !== null || state.keys.length === 0}
              onChange={(e) => {
                const key = e.target.value;
                void run("key", () => invoke("set_approval_key", { key }));
              }}
            >
              {!state.key && <option value="">Choose…</option>}
              {[...new Set([...(state.key ? [state.key] : []), ...state.keys])].map((k) => (
                <option key={k} value={k}>
                  {k.replace(/^.*\//, "").replace(/\.pub$/, "")}
                </option>
              ))}
            </select>
          </div>
        </div>
      </section>

      <section aria-labelledby="rules-title">
        <h2 id="rules-title">Repositories</h2>
        <p className="hint">
          <code>owner/name</code> wins over <code>owner/*</code>. Repositories without a rule are
          external.
        </p>
        <div className="card">
          {rules.length === 0 && <p className="empty">No rules yet, so every repository is external.</p>}
          <ul className="rows">
            {rules.map((rule, i) => (
              <RuleRow
                key={rule.pattern}
                rule={rule}
                state={state}
                disabled={locked}
                onChange={(r) => change(i, r)}
              />
            ))}
          </ul>
          {likely.length > 0 && <Suggestions owners={likely} disabled={locked} onAdd={add} />}
          {others.length > 0 && (
            <details className="more">
              <summary>Other owners ({others.length})</summary>
              <Suggestions owners={others} disabled={locked} onAdd={add} />
            </details>
          )}
          {!owners && (
            <p className="empty">
              {ownersError ? `No suggestions: ${ownersError}` : "Looking for your repositories…"}
            </p>
          )}
          <form className="actions" onSubmit={addTyped}>
            <input
              aria-label="Repository to add"
              placeholder="owner/* or owner/name"
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
              value={pattern}
              disabled={locked}
              onChange={(e) => setPattern(e.target.value)}
            />
            <Button type="submit" variant="secondary" disabled={locked || !pattern.trim()}>
              Add
            </Button>
          </form>
          {draft && (
            <div className="actions save">
              <span className="save-text">
                {busy === "save"
                  ? "Touch your key if the notice appears"
                  : "Not saved. Allowing more than before needs a touch."}
              </span>
              <Button
                variant="ghost"
                disabled={busy !== null}
                onClick={() => {
                  setDraft(null);
                  setError(null);
                }}
              >
                Discard
              </Button>
              <Button
                loading={busy === "save"}
                disabled={busy === "key"}
                onClick={() => run("save", () => invoke("save_rules", { rules }))}
              >
                Save rules
              </Button>
            </div>
          )}
        </div>
        <div aria-live="polite">{error && <p className="result error">{error}</p>}</div>
      </section>

      <TryOut unsaved={draft !== null} />
    </>
  );
}

function Suggestions({
  owners,
  disabled,
  onAdd,
}: {
  owners: Owner[];
  disabled: boolean;
  onAdd: (pattern: string, preset: Preset) => boolean;
}) {
  return (
    <ul className="rows">
      {owners.map((o) => (
        <li key={o.pattern} className="row">
          <div className="row-text">
            <code>{o.pattern}</code>
            <span className="row-detail">
              {o.reason}
              {o.clones > 0 && `, ${o.clones} cloned here`}
            </span>
          </div>
          <Button
            variant="secondary"
            size="sm"
            aria-label={`Add ${o.pattern} as internal`}
            disabled={disabled}
            onClick={() => onAdd(o.pattern, "internal")}
          >
            Add as internal
          </Button>
        </li>
      ))}
    </ul>
  );
}

function RuleRow({
  rule,
  state,
  disabled,
  onChange,
}: {
  rule: Rule;
  state: State;
  disabled: boolean;
  onChange: (rule: Rule | null) => void;
}) {
  const [open, setOpen] = useState(false);
  const preset = state.presets[rule.preset];
  const changed = Object.keys(rule.overrides).length;
  const id = `rule-${rule.pattern.replace(/\W/g, "-")}`;

  const decide = (action: string, decision: Decision) => {
    const overrides = { ...rule.overrides };
    if (preset[action] === decision) delete overrides[action];
    else overrides[action] = decision;
    onChange({ ...rule, overrides });
  };

  return (
    <li className="rule">
      <div className="rule-head">
        <div className="row-text">
          <code>{rule.pattern}</code>
          {changed > 0 && (
            <span className="row-detail">
              {changed} {changed === 1 ? "action differs" : "actions differ"} from the preset
            </span>
          )}
        </div>
        <div className="rule-controls">
          <select
            aria-label={`Preset for ${rule.pattern}`}
            value={rule.preset}
            disabled={disabled}
            onChange={(e) => onChange({ ...rule, preset: e.target.value as Preset, overrides: {} })}
          >
            {PRESETS.map((p) => (
              <option key={p.value} value={p.value}>
                {p.label}
              </option>
            ))}
          </select>
          <Button
            variant="ghost"
            size="sm"
            aria-expanded={open}
            aria-controls={id}
            aria-label={`${open ? "Hide" : "Show"} actions for ${rule.pattern}`}
            onClick={() => setOpen(!open)}
          >
            {open ? "Hide" : "Actions"}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            aria-label={`Remove the rule for ${rule.pattern}`}
            disabled={disabled}
            onClick={() => onChange(null)}
          >
            Remove
          </Button>
        </div>
      </div>
      <ul id={id} className="decisions" hidden={!open}>
        {state.actions.map((a) => (
          <li key={a.name}>
            <span>{a.label[0].toUpperCase() + a.label.slice(1)}</span>
            <SegmentedControl
              size="sm"
              variant="tray"
              aria-label={`${a.label} in ${rule.pattern}`}
              options={DECISIONS}
              value={rule.overrides[a.name] ?? preset[a.name]}
              disabled={disabled}
              onChange={(d) => decide(a.name, d)}
            />
          </li>
        ))}
      </ul>
    </li>
  );
}

function TryOut({ unsaved }: { unsaved: boolean }) {
  const [command, setCommand] = useState("");
  const [folder, setFolder] = useState<string | null>(null);
  const [checked, setChecked] = useState<Checked | null>(null);
  const [error, setError] = useState<string | null>(null);

  const attempt = async (work: () => Promise<void>) => {
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(String(e));
    }
  };

  const check = (event: FormEvent) => {
    event.preventDefault();
    void attempt(async () => setChecked(await invoke<Checked>("check_command", { command, folder })));
  };

  return (
    <section aria-labelledby="try-title">
      <h2 id="try-title">Try a command</h2>
      <p className="hint">
        Shows what the saved rules decide. The command is not run.
        {unsaved && " Your unsaved changes are not included."}
      </p>
      <div className="card">
        <form className="actions" onSubmit={check}>
          <div className="scope">
            <span className="folder">In {folder ?? "your home folder"}</span>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() =>
                attempt(async () => {
                  const picked = await invoke<string | null>("pick_folder");
                  if (picked) {
                    setFolder(picked);
                    setChecked(null);
                  }
                })
              }
            >
              Choose folder…
            </Button>
          </div>
          <input
            aria-label="Command to try"
            placeholder="gh pr merge 12 -R owner/name"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            value={command}
            onChange={(e) => {
              setCommand(e.target.value);
              setChecked(null);
            }}
          />
          <Button type="submit" variant="secondary" disabled={!command.trim()}>
            Check
          </Button>
        </form>
        <div aria-live="polite">
          {error && <p className="outcome error">{error}</p>}
          {checked && (
            <div className="outcome">
              <p className={`decision ${checked.decision}`}>{OUTCOME[checked.decision]}</p>
              {checked.findings.length === 0 && (
                <p className="row-detail">It makes no change that the rules cover.</p>
              )}
              <ul>
                {checked.findings.map((f, i) => (
                  <li key={i}>
                    <code>{f.command}</code>
                    <p className="row-detail">
                      {f.action[0].toUpperCase() + f.action.slice(1)}, {f.repo ?? "unknown repository"}.{" "}
                      {OUTCOME[f.decision]}: {f.reason}.
                    </p>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
