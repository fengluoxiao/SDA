"use strict";
// Electron control plane only. Binary parsing, coefficient preparation and
// response validation are performed by the shared Rust sdaheadphone tool.
const fs = require("node:fs/promises");
const path = require("node:path");
const crypto = require("node:crypto");
const net = require("node:net");
const tls = require("node:tls");
const https = require("node:https");
const { spawn } = require("node:child_process");

function runTool(executable, args, input) {
  return new Promise((resolve, reject) => {
    const child = spawn(executable, args, { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    let output = "", failure = "", settled = false;
    const done = (error, result) => { if (settled) return; settled = true; clearTimeout(timer); error ? reject(error) : resolve(result); };
    const timer = setTimeout(() => { child.kill(); done(Error("耳机配置验证超时")); }, 30000);
    child.on("error", error => done(error));
    child.stdout.setEncoding("utf8"); child.stderr.setEncoding("utf8");
    child.stdout.on("data", data => { output += data; if (Buffer.byteLength(output) > 524288) { child.kill(); done(Error("原生工具返回过多数据")); } });
    child.stderr.on("data", data => { if (failure.length < 16384) failure += data; });
    child.on("close", code => { if (code !== 0) done(Error(failure.trim() || `原生验证失败 (${code})`)); else { try { done(null, JSON.parse(output)); } catch { done(Error("原生工具返回无效结果")); } } });
    child.stdin.on("error", () => {}); child.stdin.end(input);
  });
}

function endpoint(value) {
  const raw = String(value || "").trim();
  const url = new URL(raw.includes("://") ? raw : `https://${raw}`);
  const host = url.hostname.replace(/^\[|\]$/g, "");
  if (url.protocol !== "https:" || !net.isIP(host) || url.username || url.password || url.search || url.hash || url.pathname !== "/") throw Error("请填写手机 IP 和端口，例如 192.168.1.8:45873");
  return { host, port: Number(url.port || 45873) };
}
function requestPinned(connection, route, body, token) {
  const payload = body === undefined ? undefined : Buffer.isBuffer(body) ? body : Buffer.from(JSON.stringify(body));
  if (payload?.length > 262144) return Promise.reject(Error("配置超过 256 KiB"));
  return new Promise((resolve, reject) => {
    const agent = new https.Agent({ keepAlive: false });
    // Hand the socket to HTTP only after the exact out-of-band certificate
    // fingerprint matches. No token/body is sent before this check.
    agent.createConnection = (_options, callback) => {
      const socket = tls.connect({ host: connection.host, port: connection.port, rejectUnauthorized: false });
      let delivered=false;
      const fail=error=>{if(delivered)return;delivered=true;socket.destroy();callback(error);};
      socket.setTimeout(10000,()=>fail(Error("手机 TLS 连接超时")));
      socket.once("secureConnect", () => {
        const raw = socket.getPeerCertificate(true).raw;
        const fingerprint = raw && crypto.createHash("sha256").update(raw).digest("hex");
        if (!fingerprint || fingerprint !== connection.fingerprint) fail(Error("手机证书指纹不匹配"));
        else {delivered=true;socket.setTimeout(0);callback(null,socket);}
      });
      socket.once("error", fail);
      return undefined;
    };
    const headers = { "Cache-Control": "no-store" };
    if (payload) { headers["Content-Length"] = payload.length; headers["Content-Type"] = Buffer.isBuffer(body) ? "application/vnd.sda.headphone" : "application/json"; }
    if (token) headers.Authorization = `Bearer ${token}`;
    const req = https.request({ hostname: connection.host, port: connection.port, path: route, method: payload ? "POST" : "GET", agent, headers }, response => {
      const chunks = []; let length = 0;
      response.on("data", data => { length += data.length; if (length > 16384) { response.destroy(); reject(Error("手机返回数据超过限制")); } else chunks.push(data); });
      response.on("error", reject);
      response.on("end", () => { agent.destroy(); try { const result = JSON.parse(Buffer.concat(chunks).toString("utf8"));
        if (response.statusCode < 200 || response.statusCode >= 300) reject(Error(`${response.statusCode}: ${result.error || "手机请求失败"}`)); else resolve(result);
      } catch (error) { reject(error); } });
    });
    req.setTimeout(10000, () => req.destroy(Error("手机连接超时"))); req.on("error", error => { agent.destroy(); reject(error); }); req.end(payload);
  });
}

function createHeadphoneEditor({ root, executable, dialog, parent, nativeApply, clipboard }) {
  let building = false, connection = null, token = null, ticket = null, sequence = 0, remoteSnapshot = null, sessionEpoch = null, lastControl = 0;
  let controlChain=Promise.resolve(), snapshotPromise=null, lastSnapshotTime=0;
  const files = new Set(); let selectedLocal = null;
  const tool = (args, input) => runTool(executable(), args, input);
  async function build(document) {
    const data = JSON.stringify(document);
    if (Buffer.byteLength(data) > 262144) throw Error("配置输入超过 256 KiB");
    if (building) throw Error("原生配置仍在准备，请稍后重试");
    building = true;
    let file;
    try {
      await fs.mkdir(root(), { recursive: true }); file = path.join(root(), crypto.randomUUID() + ".sdaheadphone");
      const result = await tool(["build", "-", "--output", file], data); files.add(file);
      // Retain only bounded editor working files. These are configuration
      // documents, never a music/loudness cache.
      while (files.size > 8) { const old = [...files].find(name => name !== selectedLocal && name !== file); if (!old) break; files.delete(old); await fs.unlink(old).catch(() => {}); }
      return { file, result };
    } catch (error) { if (file) await fs.unlink(file).catch(() => {}); throw error; }
    finally { building = false; }
  }
  const remote = async (route, body) => {
    if (!connection || !token) throw Error("请先连接手机并在手机允许调试");
    try { return await requestPinned(connection, route, body, token); }
    catch (error) { if (/401|session|会话/.test(error.message)) { token = null; ticket = null; } throw error; }
  };
  const remoteControl = (route,body) => {
    const task=controlChain.then(async()=>{const delay=250-(Date.now()-lastControl);if(delay>0)await new Promise(resolve=>setTimeout(resolve,delay));lastControl=Date.now();return remote(route,body);});
    controlChain=task.catch(()=>{});return task;
  };
  const fetchSnapshot = async (force=false) => {
    if(snapshotPromise){const previous=await snapshotPromise;if(!force)return previous;}
    const task=(async()=>{
      const delay=510-(Date.now()-lastSnapshotTime);if(delay>0)await new Promise(resolve=>setTimeout(resolve,delay));
      const result=await remote("/v1/snapshot");lastSnapshotTime=Date.now();remoteSnapshot=result;return result;
    })();
    snapshotPromise=task;try{return await task;}finally{if(snapshotPromise===task)snapshotPromise=null;}
  };
  function controlHeaders() {
    if (!remoteSnapshot) throw Error("尚未读取手机路由状态");
    return { sessionEpoch, commandSequence: ++sequence, routeRevision: remoteSnapshot.routeRevision, baseline: remoteSnapshot.baseline };
  }
  async function remoteFile(route, document) {
    const { file, result } = await build(document); const context = controlHeaders();
    const query = new URLSearchParams(Object.entries(context).map(([key, value]) => [key, String(value)]));
    const reply = await remoteControl(`${route}?${query}`, await fs.readFile(file));
    return { ...result, remote: reply };
  }
  async function operation(request) {
    if (!request || typeof request.op !== "string") throw Error("无效耳机配置操作");
    switch (request.op) {
      case "new": return tool(["new-id"]);
      case "pasteConnection": {
        const text=clipboard?.readText() || "";if(Buffer.byteLength(text)>16384)throw Error("剪贴板不是手机连接信息");
        let value;try{value=JSON.parse(text);}catch{throw Error("请先在手机复制连接信息");}
        if(value.kind!=="sdaheadphone-debug/1" || !/^[a-f0-9]{64}$/.test(value.fingerprint) || !/^\d{8}$/.test(value.code))throw Error("剪贴板不是手机连接信息");
        endpoint(value.endpoint);return {endpoint:value.endpoint,fingerprint:value.fingerprint,code:value.code};
      }
      case "openPath": {
        if(typeof request.path!=="string" || request.path.length>4096 || path.extname(request.path).toLowerCase()!==".sdaheadphone")throw Error("请选择 .sdaheadphone 文件");
        return tool(["inspect",request.path]);
      }
      case "import": {
        const options = { title: "导入耳机适配配置", properties: ["openFile"], filters: [{ name: "SDA Headphone", extensions: ["sdaheadphone", "json", "txt"] }] };
        const win = parent(); const chosen = win ? await dialog.showOpenDialog(win, options) : await dialog.showOpenDialog(options);
        if (chosen.canceled || !chosen.filePaths[0]) return null;
        const file = chosen.filePaths[0];
        if ([".json",".txt"].includes(path.extname(file).toLowerCase())) {
          const stat = await fs.stat(file); if (stat.size > 262144) throw Error("配置输入超过 256 KiB");
          // Rust reads and validates editor JSON; JS does not interpret DSP.
          await fs.mkdir(root(), { recursive: true }); const output = path.join(root(), crypto.randomUUID() + ".sdaheadphone");
          const result = await tool([path.extname(file).toLowerCase()===".txt"?"import-eq":"build", file, "--output", output]); files.add(output); return result;
        }
        return tool(["inspect", file]);
      }
      case "validate": return (await build(request.document)).result;
      case "save": {
        const built = await build(request.document);
        const safe = String(built.result.document.meta.name).replace(/[<>:"/\\|?*\x00-\x1f]/g, "_").slice(0, 100) || "Headphone";
        const options = { title: "导出耳机适配文件", defaultPath: safe + ".sdaheadphone", filters: [{ name: "SDA Headphone", extensions: ["sdaheadphone"] }] };
        const win = parent(); const chosen = win ? await dialog.showSaveDialog(win, options) : await dialog.showSaveDialog(options);
        if (chosen.canceled || !chosen.filePath) return null;
        await fs.copyFile(built.file, chosen.filePath); return built.result;
      }
      case "apply": { const built = await build(request.document); if (!await nativeApply(built.file)) throw Error("原生未应用配置；请先关闭耳机模拟并确认原生渲染器可用"); selectedLocal = built.file; return built.result; }
      case "bypass": if (!await nativeApply(null)) throw Error("原生未接受停用请求"); selectedLocal = null; return { bypassed: true };
      case "connect": {
        const fingerprint = String(request.fingerprint || "").replace(/:/g, "").toLowerCase();
        if (!/^[a-f0-9]{64}$/.test(fingerprint) || !/^\d{8}$/.test(String(request.code))) throw Error("请填写手机显示的 SHA-256 指纹和 8 位配对码");
        if (token) await remote("/v1/end", { sessionEpoch }).catch(() => {});
        connection = { ...endpoint(request.endpoint), fingerprint }; token = null; sequence = 0; sessionEpoch = null; remoteSnapshot = null;
        const result = await requestPinned(connection, "/v1/pair", { code: String(request.code), clientName: require("node:os").hostname().slice(0, 128) });
        ticket = result.ticket; return { pairing: true };
      }
      case "pollPair": {
        if (!connection || !ticket) return { connected: !!token };
        const result = await requestPinned(connection, "/v1/pair", { ticket });
        if (result.token) { token = result.token; sessionEpoch = result.sessionEpoch; ticket = null; remoteSnapshot = await fetchSnapshot(true); return { connected: true, snapshot: remoteSnapshot }; }
        return { pairing: true };
      }
      case "snapshot": remoteSnapshot = await fetchSnapshot(); return { connected: true, snapshot: remoteSnapshot };
      case "preview": return remoteFile("/v1/preview", request.document);
      case "commit": { const result = await remoteFile("/v1/commit", request.document); remoteSnapshot = await fetchSnapshot(true); return result; }
      case "compare": return remoteControl("/v1/compare", { ...controlHeaders(), selection: request.selection === "baseline" ? "baseline" : "preview" });
      case "disconnect": { if (token) await remote("/v1/end", { sessionEpoch }).catch(() => {}); token = null; ticket = null; connection = null; remoteSnapshot = null; return { connected: false }; }
      default: throw Error("无效耳机配置操作");
    }
  }
  return { operation, active:()=>!!selectedLocal, close: () => operation({ op: "disconnect" }) };
}
module.exports = { createHeadphoneEditor, requestPinned, endpoint, runTool };
