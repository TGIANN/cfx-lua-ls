// Starts cfx-lua-ls over stdio for Lua files and restarts it on demand, when the
// server path setting changes, or when the program at that path is replaced (a
// new local build: tools/dev-server.sh).

import { execFile } from "child_process";
import * as fs from "fs";
import * as path from "path";
import * as vscode from "vscode";
import { LanguageClient, LanguageClientOptions, ServerOptions } from "vscode-languageclient/node";

let client: LanguageClient | undefined;
/// The configured server file being watched for a new build.
let watched: string | undefined;
/// What the FiveM server answered (`cfxLuaLs.restartResource`, `cfxLuaLs.serverCommand`).
let serverOutput: vscode.OutputChannel | undefined;
/// The last command typed, offered again.
let lastCommand = "";

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  context.subscriptions.push(
    vscode.commands.registerCommand("cfxLuaLs.restartServer", () => restart(context)),
    // The `spell-check` quick fix: LuaLS's `lua.setConfig` add to `Lua.spell.dict`.
    vscode.commands.registerCommand("cfxLuaLs.spell.addWord", async (word: string) => {
      const config = vscode.workspace.getConfiguration("Lua");
      const words = config.get<string[]>("spell.dict") ?? [];
      if (!words.includes(word)) {
        const target = vscode.workspace.workspaceFolders
          ? vscode.ConfigurationTarget.Workspace
          : vscode.ConfigurationTarget.Global;
        await config.update("spell.dict", [...words, word], target);
      }
    }),
    // Checks every resource's stream folder; the findings go to the Problems
    // panel on the stream files.
    vscode.commands.registerCommand("cfxLuaLs.streamAudit", async () => {
      if (!client) {
        return;
      }
      const running = client;
      const r = await vscode.window.withProgress(
        { location: vscode.ProgressLocation.Notification, title: "CfxLua: checking stream folders" },
        () =>
          running.sendRequest<{ files: number; encrypted: number; errors: number; warnings: number; information: number }>(
            "cfx-lua-ls/streamAudit",
          ),
      );
      const found = r.errors + r.warnings + r.information;
      const text =
        `${r.files} stream files (${r.encrypted} encrypted, not read): ` +
        (found ? `${r.errors} errors, ${r.warnings} warnings, ${r.information} notes.` : "nothing found.");
      if (found && (await vscode.window.showInformationMessage(text, "Show Problems")) === "Show Problems") {
        await vscode.commands.executeCommand("workbench.actions.view.problems");
      } else if (!found) {
        void vscode.window.showInformationMessage(text);
      }
    }),
    vscode.commands.registerCommand("cfxLuaLs.restartResource", async () => {
      const file = vscode.window.activeTextEditor?.document.uri;
      const resource = file?.scheme === "file" ? resourceOf(file.fsPath) : undefined;
      if (!file || !resource) {
        void vscode.window.showErrorMessage("CfxLua: the open file is not in a resource (no fxmanifest.lua above it).");
        return;
      }
      await runOnServer(context, file.fsPath, `ensure "${resource}"`);
    }),
    vscode.commands.registerCommand("cfxLuaLs.serverCommand", async () => {
      const file = vscode.window.activeTextEditor?.document.uri;
      const target = file?.scheme === "file" ? file.fsPath : vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
      if (!target) {
        void vscode.window.showErrorMessage("CfxLua: open a file of the server first.");
        return;
      }
      const command = await vscode.window.showInputBox({
        title: "FiveM server console command",
        placeHolder: "refresh",
        value: lastCommand,
      });
      if (command?.trim()) {
        lastCommand = command.trim();
        await runOnServer(context, target, lastCommand);
      }
    }),
    // "Open With > CfxLua Asset Viewer" on stream files. The page has no parser:
    // the server reads the file and answers `cfx-lua-ls/assetView`.
    vscode.window.registerCustomEditorProvider("cfxLuaLs.assetViewer", new AssetViewer(context), {
      supportsMultipleEditorsPerDocument: true,
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("cfxLuaLs.server.path")) {
        watchServer(context);
        void restart(context);
      }
    }),
  );
  watchServer(context);
  await start(context);
}

export async function deactivate(): Promise<void> {
  if (watched) {
    fs.unwatchFile(watched);
    watched = undefined;
  }
  await stop();
}

/// The name of the resource a file is in: the nearest folder with a manifest.
function resourceOf(file: string): string | undefined {
  for (let dir = path.dirname(file); dir !== path.dirname(dir); dir = path.dirname(dir)) {
    if (["fxmanifest.lua", "__resource.lua"].some((name) => fs.existsSync(path.join(dir, name)))) {
      return path.basename(dir);
    }
  }
  return undefined;
}

/// Runs a console command on the FiveM server `target` belongs to (`cfx-lua-ls
/// rcon`, a process of its own: the answer can take seconds) and shows the answer.
async function runOnServer(context: vscode.ExtensionContext, target: string, command: string): Promise<void> {
  const found = serverCommand(context);
  if ("error" in found) {
    void vscode.window.showErrorMessage(`cfx-lua-ls: ${found.error}`);
    return;
  }
  if (!serverOutput) {
    serverOutput = vscode.window.createOutputChannel("FiveM Server");
    context.subscriptions.push(serverOutput);
  }
  const output = serverOutput;
  output.appendLine(`> ${command}`);
  output.show(true);
  await vscode.window.withProgress({ location: vscode.ProgressLocation.Window, title: `FiveM: ${command}` }, () =>
    new Promise<void>((done) => {
      const options = { cwd: context.extensionPath, maxBuffer: 16 << 20 };
      execFile(found.command, ["rcon", target, command], options, (error, stdout, stderr) => {
        output.appendLine((error ? stderr.trim() || error.message : stdout.trimEnd()) + "\n");
        done();
      });
    }),
  );
}

/// Restarts the server when the program at `cfxLuaLs.server.path` is replaced,
/// so a local build is in use as soon as it is written. Polled once a second:
/// a build replaces the file (renamed aside, then copied), which an fs.watch
/// handle on the old file would not follow.
function watchServer(context: vscode.ExtensionContext): void {
  if (watched) {
    fs.unwatchFile(watched);
    watched = undefined;
  }
  const configured = vscode.workspace.getConfiguration("cfxLuaLs").inspect<string>("server.path")?.globalValue?.trim();
  if (!configured || !path.isAbsolute(configured)) {
    return;
  }
  watched = configured;
  fs.watchFile(configured, { interval: 1000 }, (now, before) => {
    if (now.size > 0 && now.mtimeMs !== before.mtimeMs) {
      void restart(context).then(() => vscode.window.setStatusBarMessage("cfx-lua-ls: new build, server restarted", 4000));
    }
  });
}

/// An absolute path to the server, or an error to show.
/// The user setting, else the binary shipped in `server/`, else the first absolute
/// PATH folder that has one. A workspace setting never counts (it would let a cloned
/// repository choose the program), and a bare name is never spawned: on Windows that
/// searches the current folder, the workspace, before PATH.
function serverCommand(context: vscode.ExtensionContext): { command: string } | { error: string } {
  const configured = vscode.workspace.getConfiguration("cfxLuaLs").inspect<string>("server.path")?.globalValue?.trim();
  if (configured) {
    if (!path.isAbsolute(configured)) {
      return { error: `cfxLuaLs.server.path must be an absolute path, not "${configured}".` };
    }
    return fs.existsSync(configured) ? { command: configured } : { error: `no server at ${configured} (cfxLuaLs.server.path).` };
  }
  const exe = process.platform === "win32" ? "cfx-lua-ls.exe" : "cfx-lua-ls";
  const bundled = path.join(context.extensionPath, "server", exe);
  if (fs.existsSync(bundled)) {
    return { command: bundled };
  }
  for (const dir of (process.env.PATH ?? "").split(path.delimiter)) {
    const candidate = path.join(dir, exe);
    if (path.isAbsolute(dir) && fs.existsSync(candidate)) {
      return { command: candidate };
    }
  }
  return { error: "no cfx-lua-ls found. Set cfxLuaLs.server.path in your user settings." };
}

async function start(context: vscode.ExtensionContext): Promise<void> {
  const found = serverCommand(context);
  if ("error" in found) {
    void vscode.window.showErrorMessage(`cfx-lua-ls: ${found.error}`);
    return;
  }
  const command = found.command;
  const serverOptions: ServerOptions = { command, args: ["lsp"], options: { cwd: context.extensionPath } };
  const clientOptions: LanguageClientOptions = {
    documentSelector: [
      { scheme: "file", language: "lua" },
      { scheme: "untitled", language: "lua" },
    ],
    // LuaLS's own keys (`Lua.format.enable`, `Lua.format.defaultConfig`), sent as
    // `{ Lua: { format } }` on start and on every change.
    // `Lua.diagnostics.*`, `Lua.type.*`, `Lua.doc.*`, `Lua.hint.*` (inlay
    // hints, off unless `Lua.hint.enable`), `Lua.hover.expandAlias`, `Lua.workspace.library`,
    // `Lua.runtime.special`, `Lua.nameStyle.config` and `Lua.spell.dict` are
    // LuaLS's own settings: read, not contributed, so both extensions can be
    // installed without clashing. `Lua.cfx.*` holds this server's own switches
    // (`Lua.cfx.strict`), the `cfx.*` keys of `.luarc.json`.
    synchronize: {
      configurationSection: ["Lua.format", "Lua.diagnostics", "Lua.type", "Lua.doc", "Lua.hint", "Lua.hover", "Lua.runtime", "Lua.nameStyle", "Lua.spell", "Lua.workspace", "Lua.cfx"],
      fileEvents: vscode.workspace.createFileSystemWatcher("**/{*.lua,*.ts,*.tsx,*.mts,*.cts,*.js,*.jsx,*.vue,*.svelte,*.ydr,*.yft,*.ycd,*.sql,*.meta,items.json,weapons.json,.luarc.json,.luarc.jsonc,.editorconfig}"),
    },
    // This extension runs `cfxLuaLs.spell.addWord`, the spell-check quick fix.
    initializationOptions: { spellAddWord: true },
  };
  client = new LanguageClient("cfxLuaLs", "CfxLua Language Server", serverOptions, clientOptions);
  try {
    await client.start();
  } catch (e) {
    client = undefined;
    void vscode.window.showErrorMessage(
      `cfx-lua-ls did not start (${command}): ${e instanceof Error ? e.message : String(e)}. ` +
        "Set cfxLuaLs.server.path in your user settings.",
    );
  }
}

async function stop(): Promise<void> {
  const running = client;
  client = undefined;
  if (running?.isRunning()) {
    await running.stop();
  }
}

async function restart(context: vscode.ExtensionContext): Promise<void> {
  await stop();
  await start(context);
}

/// A read-only editor for stream files. Each page message `{ id, params }` goes to
/// the server with the document's own path (the page never chooses which file is
/// read) and the answer comes back as `{ id, result }` or `{ id, error }`.
class AssetViewer implements vscode.CustomReadonlyEditorProvider {
  constructor(private readonly context: vscode.ExtensionContext) {}

  openCustomDocument(uri: vscode.Uri): vscode.CustomDocument {
    return { uri, dispose: () => {} };
  }

  resolveCustomEditor(document: vscode.CustomDocument, panel: vscode.WebviewPanel): void {
    const media = vscode.Uri.joinPath(this.context.extensionUri, "media");
    const webview = panel.webview;
    webview.options = { enableScripts: true, localResourceRoots: [media] };
    const css = webview.asWebviewUri(vscode.Uri.joinPath(media, "viewer.css"));
    const js = webview.asWebviewUri(vscode.Uri.joinPath(media, "viewer.js"));
    webview.html = `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src ${webview.cspSource}; script-src ${webview.cspSource}; require-trusted-types-for 'script'" />
    <link rel="stylesheet" href="${css}" />
  </head>
  <body>
    <nav id="side" aria-label="Contents"></nav>
    <main id="stage"><canvas id="view" aria-label="Preview"></canvas></main>
    <p id="status" role="status"></p>
    <script src="${js}"></script>
  </body>
</html>`;
    webview.onDidReceiveMessage(async (m: { id: number; params?: Record<string, unknown> }) => {
      if (typeof m?.id !== "number") {
        return;
      }
      const running = client;
      if (!running) {
        void webview.postMessage({ id: m.id, error: "The CfxLua language server is not running." });
        return;
      }
      try {
        const result = await running.sendRequest("cfx-lua-ls/assetView", { ...m.params, path: document.uri.fsPath });
        void webview.postMessage({ id: m.id, result });
      } catch (e) {
        void webview.postMessage({ id: m.id, error: e instanceof Error ? e.message : String(e) });
      }
    });
  }
}
