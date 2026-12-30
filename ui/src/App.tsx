import { useEffect, useState } from "react";
import { backend, type NodeStatus, type Settings } from "./backend";
import { Dashboard } from "./Dashboard";
import { LogConsole } from "./LogConsole";
import { SettingsPage } from "./SettingsPage";

type Tab = "karlsen" | "wallet" | "settings" | "karlsend";

const TABS: { id: Tab; label: string }[] = [
  { id: "karlsen", label: "KARLSEN" },
  { id: "wallet", label: "WALLET" },
  { id: "settings", label: "SETTINGS" },
  { id: "karlsend", label: "KARLSEND" },
];

/**
 * The embedded wallet is same-origin, so its clicks can be observed from here. The Tauri webview
 * does not open new windows, so links that leave the app (explorer, Phantom, legacy wallet) are
 * handed to the system browser instead. Only http(s) URLs on another origin are intercepted.
 */
function routeExternalLinks(frame: HTMLIFrameElement) {
  const doc = frame.contentDocument;
  if (!doc) return;
  doc.addEventListener(
    "click",
    (e) => {
      const a = (e.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
      if (!a) return;
      let url: URL;
      try {
        url = new URL(a.href, doc.baseURI);
      } catch {
        return;
      }
      if ((url.protocol === "https:" || url.protocol === "http:") && url.origin !== window.location.origin) {
        e.preventDefault();
        void backend.openExternal(url.toString()).catch((err) => console.warn("link refused", url.toString(), err));
      }
    },
    true,
  );
}

/** Turn a listen address (e.g. 0.0.0.0:43110) into a local ws:// URL. */
function wsUrl(listen: string): string {
  const port = listen.split(":").pop() || "43110";
  return `ws://127.0.0.1:${port}`;
}

const RELEASES_URL = "https://github.com/karlsencoin/karlsen-desktop/releases";
const UPDATE_CHECK_MS = 24 * 3600 * 1000;

export function App() {
  const [tab, setTab] = useState<Tab>("karlsen");
  const [status, setStatus] = useState<NodeStatus | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [warning, setWarning] = useState<string | null>(null);
  const [update, setUpdate] = useState<string | null>(null);
  // Mount the wallet iframe on first visit and keep it alive afterwards,
  // so switching tabs does not lock the wallet.
  const [walletMounted, setWalletMounted] = useState(false);
  // Address of the node that runs, not of settings which apply after the next restart.
  // Kept while the node is stopped: a new address reloads, and so locks, the wallet.
  const [rpcListen, setRpcListen] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    const show = (s: NodeStatus) => {
      if (!alive) return;
      setStatus(s);
      if (s.rpcBorsh) setRpcListen(s.rpcBorsh);
    };
    const refresh = () => backend.status().then(show, () => {});
    refresh();
    backend.getSettings().then(setSettings, (e) => setWarning(String(e)));
    backend.settingsWarning().then(setWarning, () => {});
    const un = backend.onStatus(show);
    // Uptime ticks locally between status events.
    const id = setInterval(refresh, 1000);
    // No answer (offline, GitHub not reachable) is no problem the user has to see
    const check = () => backend.checkUpdate().then(setUpdate, () => {});
    check();
    const updates = setInterval(check, UPDATE_CHECK_MS);
    return () => {
      alive = false;
      un.then((f) => f());
      clearInterval(id);
      clearInterval(updates);
    };
  }, []);

  useEffect(() => { if (tab === "wallet") setWalletMounted(true); }, [tab]);

  const rpcUrl = wsUrl(rpcListen ?? settings?.rpcListenBorsh ?? "127.0.0.1:43110");
  const saved = (s: Settings) => {
    setSettings(s);
    setWarning(null);
  };

  return (
    <div className="app">
      <header>
        <div className="brand"><img className="brand-logo" src="/karlsen-logo.svg" alt="" />Karlsen Desktop <span className="ver">v{__APP_VERSION__}</span></div>
        <nav>
          {TABS.map((t) => (
            <button key={t.id} className={tab === t.id ? "tab active" : "tab"} onClick={() => setTab(t.id)}>{t.label}</button>
          ))}
        </nav>
      </header>
      {update && (
        <div className="banner">
          Karlsen Desktop v{update} is available.{" "}
          <a href={RELEASES_URL} onClick={(e) => { e.preventDefault(); void backend.openExternal(RELEASES_URL).catch(() => {}); }}>Open the download page</a>
          <button className="banner-close" title="Close" onClick={() => setUpdate(null)}>✕</button>
        </div>
      )}
      {warning && <div className="banner banner-warn">{warning}</div>}
      <main>
        {tab === "karlsen" && <Dashboard status={status} rpcUrl={rpcUrl} settings={settings} />}
        {tab === "settings" && <SettingsPage status={status} onSaved={saved} />}
        {tab === "karlsend" && <LogConsole />}
        {walletMounted && (settings || rpcListen) && (
          <iframe
            title="Karlsen Wallet"
            className="wallet-frame"
            style={{ display: tab === "wallet" ? "block" : "none" }}
            onLoad={(e) => routeExternalLinks(e.currentTarget)}
            src={`/wallet/index.html?node=${encodeURIComponent(rpcUrl)}`}
          />
        )}
      </main>
    </div>
  );
}
