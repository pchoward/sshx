import { useState } from "react";
import { useApp } from "../store/app";
import { Modal } from "./Dialogs";

export function UnlockSessions() {
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const unlock = async () => {
    setBusy(true);
    setError("");
    try {
      await useApp.getState().unlockSessions(password);
    } catch (issue) {
      setError(String(issue));
      setPassword("");
      setBusy(false);
    }
  };
  return <Modal title="Unlock saved sessions" footer={
    <button className="primary" disabled={busy || !password} form="unlock-sessions" type="submit">Unlock</button>
  }>
    <form id="unlock-sessions" onSubmit={(event) => {
      event.preventDefault();
      if (!busy && password) void unlock();
    }}>
      <label className="import-field">Master password
        <input autoFocus autoComplete="current-password" type="password" value={password} disabled={busy} onChange={(event) => setPassword(event.target.value)} />
      </label>
      {busy && <p role="status">Unlocking…</p>}
      {error && <p className="danger-text" role="alert">{error}</p>}
    </form>
  </Modal>;
}

export function SessionProtectionDialog({ onClose }: { onClose: () => void }) {
  const encrypted = useApp((state) => state.sessionProtection === "unlocked");
  const [current, setCurrent] = useState("");
  const [password, setPassword] = useState("");
  const [confirmation, setConfirmation] = useState("");
  const [disable, setDisable] = useState(false);
  const [understood, setUnderstood] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const valid = (!encrypted || !!current) && (disable || (!!password && password === confirmation && understood));
  const apply = async () => {
    setBusy(true);
    setError("");
    try {
      await useApp.getState().protectSessions(encrypted ? current : null, disable ? null : password);
      onClose();
    } catch (issue) {
      setError(String(issue));
      setCurrent("");
      setPassword("");
      setConfirmation("");
      setBusy(false);
    }
  };
  return <Modal title="Session protection" onClose={busy ? undefined : onClose} footer={<>
    <button onClick={onClose} disabled={busy}>Cancel</button>
    <button className="primary" type="submit" form="protect-sessions" disabled={busy || !valid}>
      {disable ? "Turn off protection" : encrypted ? "Change password" : "Encrypt saved sessions"}
    </button>
  </>}>
    <p>A master password encrypts saved session settings. SSH credentials stay in the OS keychain.</p>
    <form id="protect-sessions" onSubmit={(event) => {
      event.preventDefault();
      if (!busy && valid) void apply();
    }}>
      {encrypted && <>
        <label className="import-field">Current master password
          <input autoFocus type="password" autoComplete="current-password" value={current} disabled={busy} onChange={(event) => setCurrent(event.target.value)} />
        </label>
        <label className="check">
          <input type="checkbox" checked={disable} disabled={busy} onChange={(event) => setDisable(event.target.checked)} />
          Turn off protection
        </label>
      </>}
      {!disable && <>
        <label className="import-field">New master password
          <input autoFocus={!encrypted} type="password" autoComplete="new-password" value={password} disabled={busy} onChange={(event) => setPassword(event.target.value)} />
        </label>
        <label className="import-field">Confirm master password
          <input type="password" autoComplete="new-password" value={confirmation} disabled={busy} onChange={(event) => setConfirmation(event.target.value)} />
        </label>
        <p className="protect-warning" role="note">
          <strong>There is no way to recover a forgotten master password.</strong> Without it, your saved sessions, folders,
          buttons and bookmarks can't be opened, and you would have to set them up again. Write it down or keep it in a
          password manager.
        </p>
        <label className="check">
          <input type="checkbox" data-testid="protect-understood" checked={understood} disabled={busy} onChange={(event) => setUnderstood(event.target.checked)} />
          I understand that a forgotten master password can't be recovered
        </label>
      </>}
      {busy && <p role="status">Updating protection…</p>}
      {error && <p className="danger-text" role="alert">{error}</p>}
    </form>
  </Modal>;
}
