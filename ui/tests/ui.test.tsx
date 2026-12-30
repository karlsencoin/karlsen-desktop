import { beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const { settings, backend } = vi.hoisted(() => {
  const settings = {
    dataDir: "", autoStartNode: true, autoRestartNode: true, rpcListen: "127.0.0.1:42110", rpcListenBorsh: "127.0.0.1:43110",
    p2pListen: "0.0.0.0:42111", upnpEnabled: true, utxoIndex: true, bootstrapPeers: ["a:1", "b:2"], runInBackground: false,
    startWithSystem: false, checkForUpdates: true, extraArgs: [] as string[],
  };
  return { settings, backend: {} as Record<string, any> };
});
vi.mock("../src/backend", () => ({ backend }));
vi.mock("../src/rpc", () => ({
  NodeRpc: class { metrics = async () => { throw new Error("no rpc"); }; chainInfo = async () => { throw new Error("no rpc"); }; disconnect() {} },
}));
import { App } from "../src/App";
import { Dashboard } from "../src/Dashboard";
import { SettingsPage } from "../src/SettingsPage";
import { formatBytes } from "../src/format";

const status = (over = {}) => ({
  state: "running", pid: 1, uptimeSecs: 5, restarts: 0, lastExitCode: null, lastCrashUnix: null, lastError: null, retryInSecs: null,
  dataDir: "/d", rpcBorsh: "127.0.0.1:43110", sync: null, upnpOk: null, upnpMessage: null, ...over,
}) as any;

beforeEach(() => {
  cleanup();
  Object.assign(backend, {
    getSettings: vi.fn(async () => ({ ...settings })), saveSettings: vi.fn(async (s: any) => s), settingsWarning: vi.fn(async () => null),
    status: vi.fn(async () => status()), logs: vi.fn(async () => []), onStatus: vi.fn(async () => () => {}), onLog: vi.fn(async () => () => {}),
    start: vi.fn(async () => {}), stop: vi.fn(async () => {}), restart: vi.fn(async () => {}), deleteAndResync: vi.fn(async () => null),
    diskInfo: vi.fn(async () => ({ chainBytes: 5 * 1024 ** 3, freeBytes: 100 * 1024 ** 3, lowSpace: false })),
    blockRewardInfo: vi.fn(), openExternal: vi.fn(async () => {}), checkUpdate: vi.fn(async () => null),
  });
});

describe("settings", () => {
  it("keeps spaces while typing and splits when saving", async () => {
    render(<SettingsPage status={null} onSaved={() => {}} />);
    const args = (await screen.findByLabelText("Extra arguments")) as HTMLInputElement;
    fireEvent.change(args, { target: { value: "--archival " } });
    expect(args.value).toBe("--archival ");
    fireEvent.change(args, { target: { value: "--archival  --ram-scale=0.5" } });
    fireEvent.click(screen.getByText("Save"));
    await screen.findByText(/^Saved/);
    expect(backend.saveSettings.mock.calls[0][0]).toMatchObject({ extraArgs: ["--archival", "--ram-scale=0.5"], bootstrapPeers: ["a:1", "b:2"] });
  });

  it("shows why saving failed and keeps the input", async () => {
    backend.saveSettings = vi.fn(async () => { throw "gRPC: enter an IP address and a port"; });
    const onSaved = vi.fn();
    render(<SettingsPage status={null} onSaved={onSaved} />);
    fireEvent.change(await screen.findByLabelText("Extra arguments"), { target: { value: "--x" } });
    fireEvent.click(screen.getByText("Save & restart node"));
    await screen.findByText(/gRPC: enter/);
    expect(onSaved).not.toHaveBeenCalled();
    expect(backend.restart).not.toHaveBeenCalled();
    expect((screen.getByLabelText("Extra arguments") as HTMLInputElement).value).toBe("--x");
  });

  it("shows a failed and a cancelled resync", async () => {
    backend.deleteAndResync = vi.fn(async () => { throw "in use by another karlsend"; });
    render(<SettingsPage status={null} onSaved={() => {}} />);
    fireEvent.click(await screen.findByText("Delete chain data and resync"));
    await screen.findByText("in use by another karlsend");
    backend.deleteAndResync = vi.fn(async () => null);
    fireEvent.click(screen.getByText("Delete chain data and resync"));
    await waitFor(() => expect(screen.queryByText("in use by another karlsend")).toBeNull());
  });
});

describe("dashboard", () => {
  const show = (s: any) => render(<Dashboard status={s} rpcUrl="ws://127.0.0.1:43110" settings={settings as any} />);

  it("shows the error, the next attempt and a way to stop trying", async () => {
    show(status({ state: "crashed", lastError: "The node stopped unexpectedly. port in use", retryInSecs: 7, restarts: 2 }));
    expect(screen.getByText(/port in use.*Next attempt in 7 s/)).toBeTruthy();
    fireEvent.click(screen.getByText("Stop retrying"));
    await waitFor(() => expect(backend.stop).toHaveBeenCalled());
  });

  it("shows a failed start", async () => {
    backend.start = vi.fn(async () => { throw "The data folder /x cannot be used"; });
    show(status({ state: "stopped" }));
    fireEvent.click(screen.getByText("Start node"));
    await screen.findByText(/cannot be used/);
  });

  it("shows the sync progress, disk space and all links", async () => {
    show(status({ sync: { step: "Downloading blocks", percent: 55, etaSecs: 600 } }));
    expect(screen.getByText("Downloading blocks: 55 %")).toBeTruthy();
    expect(screen.getByText(/about 10 minutes left/)).toBeTruthy();
    await screen.findByText("5.0 GB");
    for (const l of ["KarlsenX Exchange", "Karlsen AI", "Discord", "Telegram"]) expect(screen.getByText(l)).toBeTruthy();
    fireEvent.click(screen.getByText("KarlsenX Exchange"));
    expect(backend.openExternal).toHaveBeenCalledWith("https://x.karlsencoin.org/");
  });

  it("warns about a full drive", async () => {
    backend.diskInfo = vi.fn(async () => ({ chainBytes: 0, freeBytes: 2 * 1024 ** 3, lowSpace: true }));
    show(status());
    await screen.findByText(/Only 2.0 GB free/);
  });
});

describe("app", () => {
  it("announces a new version and a damaged settings file", async () => {
    backend.checkUpdate = vi.fn(async () => "9.9.9");
    backend.settingsWarning = vi.fn(async () => "The settings file is damaged");
    render(<App />);
    await screen.findByText(/v9.9.9 is available/);
    await screen.findByText(/settings file is damaged/);
    fireEvent.click(screen.getByText("Open the download page"));
    expect(backend.openExternal).toHaveBeenCalledWith("https://github.com/karlsencoin/karlsen-desktop/releases");
  });

  it("does not reload the wallet while the node is stopped", async () => {
    let push: (s: any) => void = () => {};
    backend.status = vi.fn(async () => status({ rpcBorsh: "127.0.0.1:50000" }));
    backend.onStatus = vi.fn(async (cb: any) => { push = cb; return () => {}; });
    render(<App />);
    await screen.findByText("RUNNING");
    fireEvent.click(screen.getByText("WALLET"));
    const src = () => (screen.getByTitle("Karlsen Wallet") as HTMLIFrameElement).getAttribute("src");
    expect(src()).toContain("50000");
    backend.status = vi.fn(async () => status({ state: "stopped", rpcBorsh: null }));
    push(status({ state: "stopped", rpcBorsh: null }));
    await new Promise((r) => setTimeout(r, 50));
    expect(src()).toContain("50000");
  });
});

it("formats sizes like a file manager", () => {
  expect(formatBytes(1023)).toBe("1023 B");
  expect(formatBytes(1536 * 1024)).toBe("1.5 MB");
  expect(formatBytes(150 * 1024 ** 3)).toBe("150 GB");
});
