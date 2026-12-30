import { useEffect, useState } from "react";
import { backend, type NodeStatus, type Settings } from "./backend";

/** List values are edited as text and split when saving; splitting while typing would eat the spaces. */
const splitList = (text: string) => text.split(/[\s,]+/).filter(Boolean);
const splitArgs = (text: string) => text.split(/\s+/).filter(Boolean);

export function SettingsPage({ status, onSaved }: { status: NodeStatus | null; onSaved: (s: Settings) => void }) {
  const [s, setS] = useState<Settings | null>(null);
  const [peers, setPeers] = useState("");
  const [args, setArgs] = useState("");
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const show = (v: Settings) => {
    setS(v);
    setPeers(v.bootstrapPeers.join(" "));
    setArgs(v.extraArgs.join(" "));
    setDirty(false);
  };
  useEffect(() => { backend.getSettings().then(show, (e) => setError(String(e))); }, []);
  if (!s) return <div className="page">{error ? <div className="node-error">{error}</div> : "Loading…"}</div>;

  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => { setS({ ...s, [k]: v }); setDirty(true); };

  const run = async (action: () => Promise<string | null>) => {
    setBusy(true);
    setMsg(null);
    setError(null);
    try {
      setMsg(await action());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const save = (restart: boolean) => run(async () => {
    const stored = await backend.saveSettings({ ...s, bootstrapPeers: splitList(peers), extraArgs: splitArgs(args) });
    if (!stored) return "Not saved.";
    show(stored);
    onSaved(stored);
    if (!restart) return "Saved. Node changes apply on next restart.";
    setMsg("Saved, restarting the node…");
    await backend.restart();
    return "Saved, node restarted.";
  });

  const resync = () => run(() => backend.deleteAndResync());

  return (
    <div className="page settings">
      <section>
        <h2>Data Folder</h2>
        <input className="wide" value={s.dataDir} placeholder={status?.dataDir || "default"} onChange={(e) => set("dataDir", e.target.value)} />
        <p className="help">Empty = default location. Currently used: {status?.dataDir || "—"}</p>
      </section>

      <section>
        <h2>Node</h2>
        <label><input type="checkbox" checked={s.autoStartNode} onChange={(e) => set("autoStartNode", e.target.checked)} /> Start node automatically when Karlsen Desktop opens</label>
        <label><input type="checkbox" checked={s.autoRestartNode} onChange={(e) => set("autoRestartNode", e.target.checked)} /> Restart node automatically if it stops unexpectedly</label>
        <label><input type="checkbox" checked={s.utxoIndex} onChange={(e) => set("utxoIndex", e.target.checked)} /> UTXO index (required by the wallet)</label>
        <label><input type="checkbox" checked={s.upnpEnabled} onChange={(e) => set("upnpEnabled", e.target.checked)} /> UPnP: ask your router to open the P2P port so other nodes can reach yours (recommended)</label>
        <p className="help">
          Nodes that accept connections from the internet make the Karlsen network stronger. With UPnP on, your public IP
          address is visible to other nodes and your node uses some upload bandwidth to serve them. Turn it off if you do
          not want that; your node and wallet keep working either way. The KARLSEN tab shows whether other nodes can reach you.
        </p>
        <label><input type="checkbox" checked={s.runInBackground} onChange={(e) => set("runInBackground", e.target.checked)} /> Keep running in the system tray when the window is closed</label>
        <label><input type="checkbox" checked={s.startWithSystem} onChange={(e) => set("startWithSystem", e.target.checked)} /> Start Karlsen Desktop in the system tray when I log in to this computer</label>
        <label><input type="checkbox" checked={s.checkForUpdates} onChange={(e) => set("checkForUpdates", e.target.checked)} /> Tell me when a new version is available (asks GitHub once a day, installs nothing)</label>
        <p className="help">A node that runs all the time helps the network most and is always in sync when you need it.</p>
      </section>

      <section>
        <h2>Network Addresses</h2>
        <div className="grid2">
          <span>gRPC</span><input value={s.rpcListen} onChange={(e) => set("rpcListen", e.target.value)} />
          <span>wRPC (Borsh)</span><input value={s.rpcListenBorsh} onChange={(e) => set("rpcListenBorsh", e.target.value)} />
          <span>P2P</span><input value={s.p2pListen} onChange={(e) => set("p2pListen", e.target.value)} />
          <span>Bootstrap peers</span>
          <input aria-label="Bootstrap peers" value={peers} onChange={(e) => { setPeers(e.target.value); setDirty(true); }} />
          <span>Extra arguments</span>
          <input aria-label="Extra arguments" value={args} onChange={(e) => { setArgs(e.target.value); setDirty(true); }} />
        </div>
        <p className="help">Binding RPC to 0.0.0.0 exposes your node's RPC to your network. Keep 127.0.0.1 unless you know you need it.</p>
      </section>

      <div className="actions">
        <button disabled={!dirty || busy} onClick={() => save(false)}>Save</button>
        <button className="primary" disabled={!dirty || busy} onClick={() => save(true)}>Save & restart node</button>
        {msg && <span className="hint">{msg}</span>}
      </div>
      {error && <div className="node-error settings-error">{error}</div>}

      <section>
        <h2>Maintenance</h2>
        <button className="danger" disabled={busy} onClick={resync}>Delete chain data and resync</button>
      </section>
    </div>
  );
}
