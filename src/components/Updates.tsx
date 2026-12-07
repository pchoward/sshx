// "Check for updates" dialog and the slim banner shown when one is found at startup.

import { backend } from "../api/backend";
import { useApp } from "../store/app";
import { bannerVisible, useUpdates } from "../store/updates";
import { Modal } from "./Dialogs";

const mb = (n: number) => `${(n / 1_000_000).toFixed(1)} MB`;

function openConnections(): number {
  const live = new Set(["connected", "connecting", "authenticating"]);
  return useApp.getState().tabs.filter((t) => live.has(t.state)).length;
}

function Progress() {
  const status = useUpdates((s) => s.status);
  if (status.kind === "installing") return <span>Installing… sshx restarts by itself.</span>;
  if (status.kind !== "downloading") return null;
  const pct = status.total ? Math.min(100, (status.downloaded / status.total) * 100) : null;
  return (
    <span className="update-progress">
      <progress max={100} value={pct ?? undefined} />
      <span>{status.total ? `${mb(status.downloaded)} of ${mb(status.total)}` : mb(status.downloaded)}</span>
    </span>
  );
}

export function UpdateBanner() {
  const s = useUpdates();
  if (!bannerVisible(s)) return null;
  const busy = s.status.kind === "downloading" || s.status.kind === "installing";
  return (
    <div className="editor-banner info update-banner" role="status" data-testid="update-banner">
      <span>{busy ? `Updating to sshx ${s.info!.version}` : `sshx ${s.info!.version} is available.`}</span>
      {busy ? <Progress /> : <>
        <button className="primary" onClick={() => s.openDialog(true)}>What's new…</button>
        <button onClick={s.skip}>Skip this version</button>
      </>}
    </div>
  );
}

export function UpdateDialog() {
  const s = useUpdates();
  if (!s.dialogOpen) return null;
  const { status, info } = s;
  const busy = status.kind === "downloading" || status.kind === "installing";
  const close = () => !busy && s.openDialog(false);
  const conns = openConnections();
  const canInstall = info && !info.manualReason && (status.kind === "available" || status.kind === "error");

  return (
    <Modal
      title="Updates"
      onClose={close}
      footer={<>
        <label className="check update-auto">
          <input type="checkbox" checked={s.auto} onChange={(e) => s.setAuto(e.target.checked)} data-testid="update-auto" />
          Check for updates when sshx starts
        </label>
        <span className="spacer" />
        {!info && <button onClick={() => void s.check()} disabled={status.kind === "checking"}>Check again</button>}
        {info?.manualReason && <button className="primary" onClick={() => void backend().then((b) => b.updateOpenPage())}>Open download page</button>}
        {canInstall && <button className="primary" onClick={() => void s.install()} data-testid="update-install">Install and restart</button>}
        <button onClick={close} disabled={busy}>Close</button>
      </>}
    >
      {status.kind === "checking" && <p><span className="spinner" /> Checking for updates…</p>}
      {status.kind === "current" && !info && <p data-testid="update-current">You have the latest version.</p>}
      {status.kind === "error" && <p role="alert" className="danger-text">{status.message}</p>}
      {info && <>
        <p><strong>sshx {info.version}</strong> is available. You have {info.currentVersion}.</p>
        {info.notes && <pre className="update-notes">{info.notes}</pre>}
        {info.manualReason && <p className="warn-box">{info.manualReason} Download the new version from the release page.</p>}
        {canInstall && conns > 0 && (
          <p className="warn-box">sshx restarts to finish the update. This closes {conns} open {conns === 1 ? "connection" : "connections"}.</p>
        )}
        {busy && <p><Progress /></p>}
      </>}
      <p className="muted small">The check downloads a small file from GitHub. It sends nothing about you or your sessions. Updates are signed and verified before installing.</p>
    </Modal>
  );
}
