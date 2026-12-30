// Typed wrappers around the Rust backend commands and events.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type NodeState = "stopped" | "starting" | "running" | "stopping" | "crashed";

export interface NodeStatus {
  state: NodeState;
  pid: number | null;
  uptimeSecs: number | null;
  restarts: number;
  lastExitCode: number | null;
  /** Unix time (seconds) of the last unexpected exit. */
  lastCrashUnix: number | null;
  /** Why the node does not run or stopped. */
  lastError: string | null;
  /** Seconds until the next automatic start after an unexpected exit. */
  retryInSecs: number | null;
  dataDir: string;
  /** wRPC address the running node was started with. */
  rpcBorsh: string | null;
  sync: SyncStatus | null;
  /** Result of the UPnP port mapping, null while unknown. */
  upnpOk: boolean | null;
  upnpMessage: string | null;
}

export interface SyncStatus {
  step: string;
  /** Progress of this step, null if unknown. */
  percent: number | null;
  etaSecs: number | null;
}

export interface DiskInfo {
  chainBytes: number;
  freeBytes: number | null;
  lowSpace: boolean;
}

export interface Settings {
  dataDir: string;
  autoStartNode: boolean;
  autoRestartNode: boolean;
  rpcListen: string;
  rpcListenBorsh: string;
  p2pListen: string;
  upnpEnabled: boolean;
  utxoIndex: boolean;
  bootstrapPeers: string[];
  runInBackground: boolean;
  startWithSystem: boolean;
  checkForUpdates: boolean;
  extraArgs: string[];
}

/** Mainnet block reward schedule, computed in Rust from the karlsend subsidy table. */
export interface BlockRewardInfo {
  currentRewardSompi: number;
  nextRewardSompi: number;
  nextReductionDaaScore: number | null;
  secondsUntilNextReduction: number | null;
}

export const backend = {
  blockRewardInfo: (daaScore: bigint) =>
    invoke<BlockRewardInfo>("block_reward_info", { daaScore: Number(daaScore) }),
  status: () => invoke<NodeStatus>("node_status"),
  logs: () => invoke<string[]>("node_logs"),
  start: () => invoke<void>("node_start"),
  stop: () => invoke<void>("node_stop"),
  restart: () => invoke<void>("node_restart"),
  /** Asks for confirmation in a system window; null if the user cancelled. */
  deleteAndResync: () => invoke<string | null>("node_delete_and_resync"),
  getSettings: () => invoke<Settings>("get_settings"),
  settingsWarning: () => invoke<string | null>("settings_warning"),
  /** Returns the settings as stored, null if the user cancelled the confirmation. */
  saveSettings: (settings: Settings) => invoke<Settings | null>("save_settings", { settings }),
  diskInfo: () => invoke<DiskInfo>("disk_info"),
  /** Opens a known page in the system browser. */
  openExternal: (url: string) => invoke<void>("open_external", { url }),
  /** Newer version, null if there is none. */
  checkUpdate: () => invoke<string | null>("check_update"),
  onStatus: (cb: (s: NodeStatus) => void): Promise<UnlistenFn> =>
    listen<NodeStatus>("node-status", (e) => cb(e.payload)),
  onLog: (cb: (line: string) => void): Promise<UnlistenFn> =>
    listen<string>("node-log", (e) => cb(e.payload)),
};
