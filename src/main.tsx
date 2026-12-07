import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { isTauri } from "./api/backend";
import { detachedPrefix } from "./lib/detachedProtocol";
import "./styles.css";

async function mount() {
  const root = createRoot(document.getElementById("root")!);
  if (isTauri) {
    const { getCurrentWebviewWindow } = await import("@tauri-apps/api/webviewWindow");
    const label = getCurrentWebviewWindow().label;
    if (label.startsWith(detachedPrefix)) {
      const { DetachedTab } = await import("./components/DetachedTab");
      root.render(<DetachedTab id={label.slice(detachedPrefix.length)} />);
      return;
    }
  }
  root.render(<StrictMode><App /></StrictMode>);
}

void mount();
