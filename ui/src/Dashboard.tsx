import { useEffect, useRef, useState } from "react";
import { backend, type BlockRewardInfo, type DiskInfo, type NodeStatus, type Settings } from "./backend";
import { NodeRpc, type ChainInfo, type NodeMetrics } from "./rpc";
import {
  formatBytes,
  formatDifficulty,
  formatDuration,
  formatFeeRate,
  formatFeeTime,
  formatHashrate,
  formatInt,
  formatKls,
  formatLocalDateTime,
  formatMedianTime,
  formatPercent,
  formatUptime,
  formatUtc,
} from "./format";

const POLL_MS = 2000;
/** Supply and fee estimates change slowly; poll them less often. */
const CHAIN_POLL_MS = 10_000;
const DISK_POLL_MS = 60_000;
/** Values older than this are not shown as current. */
const STALE_MS = 10_000;
/** Block detail page on the explorer; the block hash is appended. */
const EXPLORER_BLOCK_URL = "https://explorer.karlsencoin.org/blocks/";
/**
 * Karlsen network difficulty as shown on karlsencoin.org and KGI: the raw getBlockDagInfo
 * difficulty × 2, so that at 1 BPS it matches the network hashrate (H/s) as reported by
 * the REST server (/info/hashrate) and kls_bridge. Keep all Karlsen surfaces consistent.
 */
function networkDifficulty(raw: number): number {
  return raw * 2;
}

/**
 * Inbound peers arrive only after the node's address has spread through the network,
 * so "not reachable" is not claimed before the node has been up this long.
 */
const REACHABILITY_GRACE_SECS = 15 * 60;

/** Number of DAG tip hashes shown. */
const MAX_TIPS = 6;

export const LINKS = [
  { label: "Karlsen Graph Interface (KGI)", url: "https://kgi.karlsencoin.org/" },
  { label: "Block Explorer", url: "https://explorer.karlsencoin.org/" },
  { label: "KarlsenX Exchange", url: "https://x.karlsencoin.org/" },
  { label: "Karlsen AI", url: "https://ai.karlsencoin.org/" },
  { label: "Web Wallet", url: "https://wallet.karlsencoin.org/" },
  { label: "Website", url: "https://karlsencoin.org/" },
  { label: "Discord", url: "https://discord.gg/QyrvshRBJV" },
  { label: "Telegram", url: "https://t.me/KarlsenCoin" },
  { label: "Source Code", url: "https://github.com/karlsencoin" },
];

function Tile({ label, value, title, sub }: { label: string; value: string; title?: string; sub?: string }) {
  return (
    <div className="tile" title={title ?? (sub ? `${value} · ${sub}` : value)}>
      <div className="tile-label">{label}</div>
      <div className="tile-value">{value}</div>
      {sub && <div className="tile-sub">{sub}</div>}
    </div>
  );
}

function open(url: string) {
  return (e: React.MouseEvent) => {
    e.preventDefault();
    void backend.openExternal(url).catch((err) => console.warn("link refused", url, err));
  };
}

/** "crashed 2× · last 23:01:12 · exit code 1", shown only while a crash streak is active. */
function crashLabel(status: NodeStatus | null): string | null {
  if (!status || status.restarts === 0) return null;
  const parts = [`crashed ${status.restarts}×`];
  if (status.lastCrashUnix != null) parts.push(`last ${formatLocalDateTime(status.lastCrashUnix * 1000).slice(11)}`);
  if (status.lastExitCode != null) parts.push(`exit code ${status.lastExitCode}`);
  return parts.join(" · ");
}

type Reachability = "yes" | "no" | "checking" | "unknown";

/** Whether other nodes can connect to this one, judged from inbound peer connections. */
function reachability(m: NodeMetrics | null, status: NodeStatus | null): Reachability {
  if (!m || status?.state !== "running") return "unknown";
  if (m.inboundPeers > 0) return "yes";
  // The node did not report peer directions: do not claim "not reachable" on missing data.
  if (m.peers > 0 && m.inboundPeers + m.outboundPeers === 0) return "unknown";
  return (status.uptimeSecs ?? 0) >= REACHABILITY_GRACE_SECS ? "no" : "checking";
}

const REACHABILITY_LABEL: Record<Reachability, string> = {
  yes: "YES",
  no: "NO",
  checking: "CHECKING…",
  unknown: "—",
};

/** P2P port from a listen address such as 0.0.0.0:42111 or [::]:42111. */
function p2pPort(listen: string | undefined): string {
  return listen?.split(":").pop() || "42111";
}

function syncLabel(m: NodeMetrics | null): string {
  if (!m) return "WAITING…";
  if (m.isSynced) return "SYNCED";
  // Nothing received yet: the time of the first block of the chain would say "1900 days behind"
  if (m.headerCount === 0n) return m.peers === 0 ? "CONNECTING…" : "SYNCING…";
  const behindSecs = Math.max(0, (Date.now() - Number(m.pastMedianTime)) / 1000);
  const days = behindSecs / 86400;
  return days >= 1 ? `SYNCING (${days.toFixed(1)} d behind)` : `SYNCING (${Math.round(behindSecs / 60)} min behind)`;
}

/** Progress of the download, shown until the node is synced. */
function SyncBar({ status }: { status: NodeStatus }) {
  const sync = status.sync;
  if (!sync) return null;
  return (
    <div className="sync">
      <div className="sync-text">
        <span>{sync.step}{sync.percent != null && `: ${sync.percent} %`}</span>
        <span>{sync.etaSecs != null && sync.percent !== 100 && `about ${formatDuration(Math.max(60, sync.etaSecs))} left for this step`}</span>
      </div>
      <progress max={100} value={sync.percent ?? undefined} />
      <div className="help">
        The first sync downloads the recent chain in several steps and can take from minutes to hours. You can use the wallet
        in the meantime.
      </div>
    </div>
  );
}

/** All three fee levels are the same while blocks have room. */
function sameFees(c: ChainInfo): boolean {
  return !!c.lowFee && c.lowFee.feerate === c.normalFee?.feerate && c.lowFee.feerate === c.priorityFee?.feerate;
}

export function Dashboard({ status, rpcUrl, settings }: { status: NodeStatus | null; rpcUrl: string; settings: Settings | null }) {
  const [metrics, setMetrics] = useState<NodeMetrics | null>(null);
  const [rpcError, setRpcError] = useState<string | null>(null);
  const [chain, setChain] = useState<ChainInfo | null>(null);
  const [reward, setReward] = useState<BlockRewardInfo | null>(null);
  const [disk, setDisk] = useState<DiskInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const rpc = useRef<NodeRpc | null>(null);

  const act = async (action: () => Promise<void>) => {
    setBusy(true);
    setActionError(null);
    try {
      await action();
    } catch (e) {
      setActionError(String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    rpc.current = new NodeRpc(rpcUrl);
    let alive = true;
    let last = Date.now();
    const tick = async () => {
      if (status?.state !== "running") {
        setMetrics(null);
        return;
      }
      // Also covers a request that never gets an answer
      if (Date.now() - last > STALE_MS) setMetrics(null);
      try {
        const m = await rpc.current!.metrics();
        if (alive) {
          last = Date.now();
          setMetrics(m);
          setRpcError(null);
        }
      } catch (e) {
        if (alive) setRpcError(String(e));
      }
    };
    tick();
    const id = setInterval(tick, POLL_MS);
    return () => {
      alive = false;
      clearInterval(id);
      rpc.current?.disconnect();
    };
  }, [rpcUrl, status?.state]);

  // Supply and fee estimates: separate, slower loop sharing the same RPC client.
  useEffect(() => {
    let alive = true;
    const tick = async () => {
      if (status?.state !== "running" || !rpc.current) {
        setChain(null);
        return;
      }
      try {
        const c = await rpc.current.chainInfo();
        if (alive) setChain(c);
      } catch {
        /* node still starting; the metrics loop reports RPC errors */
      }
    };
    tick();
    const id = setInterval(tick, CHAIN_POLL_MS);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [rpcUrl, status?.state]);

  useEffect(() => {
    let alive = true;
    const tick = () => backend.diskInfo().then((d) => alive && setDisk(d), () => {});
    tick();
    const id = setInterval(tick, DISK_POLL_MS);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [status?.dataDir]);

  // Block reward depends only on the DAA score; recompute when it moves.
  const daaScore = metrics?.virtualDaaScore;
  useEffect(() => {
    if (daaScore == null) return;
    let alive = true;
    backend
      .blockRewardInfo(daaScore)
      .then((r) => alive && setReward(r))
      .catch(() => alive && setReward(null));
    return () => {
      alive = false;
    };
  }, [daaScore]);

  const state = status?.state ?? "stopped";
  const reach = reachability(metrics, status);
  const port = p2pPort(settings?.p2pListen);
  const running = state === "running" || state === "starting";

  return (
    <div className="page">
      <section>
        <h2>Services</h2>
        <div className="node-header">
          <div>
            <div className="node-title">KARLSEND</div>
            <div className="node-sub">
              {metrics ? `v${metrics.serverVersion}` : "rusty-karlsen"} · <span className={`state state-${state}`}>{state.toUpperCase()}</span>
              {crashLabel(status) && <> · <span className="state-crashed">{crashLabel(status)}</span></>}
            </div>
          </div>
          <div className="actions">
            {running ? (
              <>
                <button disabled={busy} onClick={() => act(backend.restart)}>Restart</button>
                <button disabled={busy} onClick={() => act(backend.stop)}>Stop</button>
              </>
            ) : (
              <>
                {status?.retryInSecs != null && <button disabled={busy} onClick={() => act(backend.stop)}>Stop retrying</button>}
                <button className="primary" disabled={busy || state === "stopping"} onClick={() => act(backend.start)}>Start node</button>
              </>
            )}
          </div>
        </div>

        {(status?.lastError || actionError) && (
          <div className="node-error">
            {status?.lastError ?? actionError}
            {status?.retryInSecs != null && ` Next attempt in ${status.retryInSecs} s.`}
          </div>
        )}
        {disk?.lowSpace && (
          <div className="node-error">
            Only {formatBytes(disk.freeBytes ?? 0)} free on the drive of the data folder. The node stops when the drive is full.
          </div>
        )}
        {status && !metrics?.isSynced && <SyncBar status={status} />}
        <div className="tiles">
          <Tile label="Uptime" value={formatUptime(status?.uptimeSecs ?? null)} />
          <Tile label="Network" value={metrics?.networkName.toUpperCase() ?? "KARLSEN-MAINNET"} />
          <Tile
            label="Peers"
            value={metrics ? String(metrics.peers) : "—"}
            sub={
              metrics && metrics.inboundPeers + metrics.outboundPeers > 0
                ? `inbound ${metrics.inboundPeers} · outbound ${metrics.outboundPeers}`
                : undefined
            }
          />
          <Tile
            label="Reachable from Internet"
            value={REACHABILITY_LABEL[reach]}
            title={
              reach === "yes"
                ? `${metrics?.inboundPeers} other node(s) connected to yours: you are strengthening the Karlsen network.`
                : reach === "checking"
                  ? "Waiting for other nodes to connect; this can take several minutes after start."
                  : undefined
            }
            sub={settings ? `UPnP ${settings.upnpEnabled ? "on" : "off"} · port ${port}` : undefined}
          />
          <Tile label="Headers" value={metrics ? formatInt(metrics.headerCount) : "—"} />
          <Tile label="Blocks" value={metrics ? formatInt(metrics.blockCount) : "—"} />
          <Tile label="DAA Score" value={metrics ? formatInt(metrics.virtualDaaScore) : "—"} />
          <Tile label="DAG Sync" value={syncLabel(metrics)} />
          <Tile
            label="Median Time (local)"
            value={metrics ? formatMedianTime(metrics.pastMedianTime) : "—"}
            title={metrics ? formatUtc(Number(metrics.pastMedianTime)) : undefined}
          />
          <Tile label="Network Hashrate" value={metrics ? formatHashrate(metrics.networkHashesPerSecond) : "N/A"} />
          <Tile
            label="Difficulty"
            value={metrics ? formatDifficulty(networkDifficulty(metrics.difficulty)) : "—"}
            title={
              metrics
                ? `${formatInt(Math.round(networkDifficulty(metrics.difficulty)))} (node getBlockDagInfo value × 2: ${formatInt(Math.round(metrics.difficulty))})`
                : undefined
            }
          />
          <Tile label="Mempool" value={metrics ? formatInt(metrics.mempoolSize) : "—"} />
          <Tile label="UTXO Index" value={metrics ? (metrics.hasUtxoIndex ? "ENABLED" : "DISABLED") : "—"} />
          <Tile
            label="Chain Data"
            value={disk ? formatBytes(disk.chainBytes) : "—"}
            sub={disk?.freeBytes != null ? `${formatBytes(disk.freeBytes)} free` : undefined}
            title={status?.dataDir}
          />
        </div>
        {reach === "no" && (
          <div className="hint">
            No other node has connected to yours yet. Your node works fine for you, but if other nodes can reach it,
            it strengthens the Karlsen network:{" "}
            {settings?.upnpEnabled
              ? `${status?.upnpMessage ?? "Your router may not support UPnP or has it disabled."} ${
                  status?.upnpOk ? "Check whether a firewall on this computer blocks it, or forward" : "You can forward"
                } TCP port ${port} on your router to this computer.`
              : `turn on UPnP in Settings, or forward TCP port ${port} on your router to this computer.`}
          </div>
        )}
        {rpcError && state === "running" && <div className="hint">Waiting for node RPC on {rpcUrl}… ({rpcError})</div>}
      </section>

      <section>
        <h2>Karlsen Chain</h2>
        <div className="tiles">
          <Tile label="Circulating Supply" value={chain ? formatKls(chain.circulatingSompi, 0) : "—"} />
          <Tile label="Maximum Supply" value={chain ? formatKls(chain.maxSompi, 0) : "—"} />
          <Tile label="Mined (of Maximum Supply)" value={chain ? formatPercent(chain.circulatingSompi, chain.maxSompi) : "—"} />
          <Tile label="Block Reward (per Block)" value={reward ? formatKls(BigInt(reward.currentRewardSompi)) : "—"} />
          <Tile
            label="Next Block Reward Reduction"
            value={
              reward?.secondsUntilNextReduction != null
                ? `in ${formatDuration(reward.secondsUntilNextReduction)}`
                : reward
                  ? "Emission complete"
                  : "—"
            }
            title={
              reward?.secondsUntilNextReduction != null
                ? `${formatLocalDateTime(Date.now() + reward.secondsUntilNextReduction * 1000)} · DAA score ${formatInt(reward.nextReductionDaaScore ?? 0)}`
                : undefined
            }
          />
          <Tile
            label="Block Reward after Reduction"
            value={reward?.nextReductionDaaScore != null ? formatKls(BigInt(reward.nextRewardSompi)) : "—"}
          />
        </div>
        {metrics && !metrics.isSynced && <div className="hint">Supply and rewards reflect the local node and are final once it is synced.</div>}
      </section>

      <section>
        <h2>Transaction Fee Estimates</h2>
        <div className="tiles">
          {chain && sameFees(chain) ? (
            <Tile label="Fee Rate" value={formatFeeRate(chain.lowFee)} sub="no extra fee needed" />
          ) : (
            <>
              <Tile label="Priority Fee Rate" value={chain ? formatFeeRate(chain.priorityFee) : "—"} sub={chain ? formatFeeTime(chain.priorityFee) : undefined} />
              <Tile label="Normal Fee Rate" value={chain ? formatFeeRate(chain.normalFee) : "—"} sub={chain ? formatFeeTime(chain.normalFee) : undefined} />
              <Tile label="Low Fee Rate" value={chain ? formatFeeRate(chain.lowFee) : "—"} sub={chain ? formatFeeTime(chain.lowFee) : undefined} />
            </>
          )}
        </div>
        <div className="help">Fee = fee rate × transaction mass (grams). A simple one-input, two-output transfer is a few thousand grams.</div>
      </section>

      <section>
        <h2>Current DAG Tips</h2>
        {metrics && metrics.tipHashes.length > 0 ? (
          <ul className="tips">
            {metrics.tipHashes.slice(0, MAX_TIPS).map((h) => (
              <li key={h}>
                <a href={EXPLORER_BLOCK_URL + h} onClick={open(EXPLORER_BLOCK_URL + h)} title="Open in Block Explorer">
                  {h}
                </a>
              </li>
            ))}
          </ul>
        ) : (
          <div className="hint">—</div>
        )}
      </section>

      <section>
        <h2>Karlsen Resources</h2>
        <ul className="links">
          {LINKS.map((l) => (
            <li key={l.url}>
              <a href={l.url} onClick={open(l.url)}>{l.label}</a>
            </li>
          ))}
        </ul>
      </section>
    </div>
  );
}
