import { createHash } from 'node:crypto';
import { spawn, execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdir, readFile, writeFile, rename, rm, stat, open, statfs } from 'node:fs/promises';
import { existsSync, statSync, createReadStream } from 'node:fs';
import { dirname, join } from 'node:path';
import { gpuMemory } from './gpu.js';
import { CATALOG, DEFAULT_S2S_MODEL_ID, migrateS2sModelId, modelById, isUsable, isDownloadable } from './catalog.js';
import { SpeechWorker } from '../speech-worker.js';
import { TorchBackend } from './torch.js';
import { MoshiWorker } from './moshi.js';
import { effectiveLanguage } from '../power-settings.js';
import { ensure, UserError } from '../store.js';
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
const fmtMb = (n) => Number.isFinite(n) ? `${(n / 1024).toFixed(1)} GiB` : 'unknown';
const validFree = (gpu) => Number.isFinite(gpu?.free) && gpu.free >= 0 && (!Number.isFinite(gpu.total) || gpu.free <= gpu.total);
const fits = (m, free, reserve) => Number.isFinite(m.vramEstimateMb) && m.vramEstimateMb + reserve <= free;
export class ModelManager {
  constructor({ root, dataDir = join(root, 'data'), exe, device = 'gpu', python, ffmpeg = 'ffmpeg', tools = {}, env = process.env, log = console.log, fetchImpl = fetch, hfToken = '', spawnImpl = spawn, gpuProbe = gpuMemory, moshiDir = '' }) {
    Object.assign(this, { root, dataDir, exe, device, python, ffmpeg, tools, env, log, fetch: fetchImpl, hfToken, spawnImpl, gpuProbe });
    // moshi.cpp ships its own runtime directory; CUDA kernels are ~6x slower than
    // Vulkan for these models on RTX 50 cards, so the backend always asks for Vulkan.
    this.moshiDir = moshiDir || env.HARU_MOSHI_DIR || join(root, 'vendor', 'moshi.cpp-0.8.0', 'moshi-bin-win-x64-v0.8.0-beta');
    this.moshiDevice = /^(vulkan|cuda|metal|cpu)/i.test(this.device) ? this.device : 'Vulkan0';
    this.stateFile = join(dataDir, 'model-state.json');
    this.benchFile = join(dataDir, 'model-benchmarks.json');
    this.catalog = CATALOG;
    this.activeId = null;
    this.client = null;
    this.info = null;
    this.loadedAt = null;
    this.lastError = null;
    this.switching = false;
    this.switchCount = 0;
    // Automatic fallback: never replaces the saved selection, only the loaded model.
    this.preferredId = null;
    this.autoDegrade = env.HARU_AUTO_DEGRADE !== '0' && env.HARU_AUTO_DEGRADE !== 'false';
    const reserve = Number(String(env.HARU_VRAM_RESERVE_MB ?? '').trim() || 512);
    this.vramReserveMb = Number.isFinite(reserve) && reserve >= 0 ? reserve : 512;
    this.minFreeMb = Number(env.HARU_MIN_FREE_VRAM_MB) || 1024;
    this.loadedUsageMb = null;
    this.degrade = null;
    this.pressureHits = 0;
    this.calmHits = 0;
    this.autoCooldownUntil = 0;
    // Thresholds for automatic downgrade/restore. They are overridden by the
    // persisted control settings (src/power-settings.js) when the host applies them.
    this.pressure = { pressureUtil: 90, pressureFreeMb: 2048, pressureHits: 2, restoreHits: 4, downgradeCooldownMs: 120000, restoreCooldownMs: 60000 };
  }
  dirFor(m) { return join(this.root, 'models', m.dir); }
  pathFor(m) { return join(this.dirFor(m), m.file ?? m.files?.[0]?.name); }
  fileOk(m, f) {
    const p = join(this.dirFor(m), f.name);
    if (!existsSync(p)) return false;
    return f.size ? statSync(p).size === f.size : true;
  }
  installed(m) { return isDownloadable(m) && !!m.files?.length && m.files.every((f) => this.fileOk(m, f)); }
  installedSize(m) {
    try { return m.files.reduce((n, f) => n + (existsSync(join(this.dirFor(m), f.name)) ? statSync(join(this.dirFor(m), f.name)).size : 0), 0); } catch { return 0; }
  }
  async benchmarks() { try { return JSON.parse(await readFile(this.benchFile, 'utf8')); } catch { return {}; } }
  async persist() {
    await mkdir(this.dataDir, { recursive: true });
    const tmp = this.stateFile + '.tmp';
    await writeFile(tmp, JSON.stringify({ schema: 1, active: this.activeId, preferred: this.preferredId ?? this.activeId, autoDegrade: this.autoDegrade, updated: Date.now() }, null, 2));
    await rename(tmp, this.stateFile);
  }
  async readState() { try { return JSON.parse(await readFile(this.stateFile, 'utf8')); } catch { return {}; } }
  async init({ autoLoad = true, power } = {}) {
    const state = await this.readState();
    if (typeof state.autoDegrade === 'boolean') this.autoDegrade = state.autoDegrade;
    if (power) this.applyPowerSettings(power);
    const savedId = state.preferred ?? state.active ?? null;
    const wantedId = migrateS2sModelId(savedId);
    this.preferredId = wantedId;
    const installed = this.usableInstalled().filter((m) => !m.manualDownload || m.id === wantedId);
    if (!installed.length && !autoLoad) { this.activeId = null; return this.current(); }
    ensure(installed.length > 0, 'No AI model is installed. Run START.cmd once to download the default model.');
    const wanted = wantedId ? modelById(wantedId) : null;
    if (wanted && (!isUsable(wanted) || !this.installed(wanted))) {
      this.activeId = null;
      this.lastError = `${wanted.label} is selected but ${isUsable(wanted) ? 'its files are incomplete' : 'it is not usable on this PC'}. Open /model to download or choose another model.`;
      return this.current();
    }
    const target = wanted ?? (installed.find((m) => m.id === DEFAULT_S2S_MODEL_ID) ?? installed[0]);
    this.preferredId = target.id;
    this.activeId = target.id;
    if (autoLoad) {
      try {
        const gpu = await this.gpuProbe();
        const fit = this.chooseFit(target, gpu);
        if (fit.id !== target.id) {
          this.degrade = { from: target.id, to: fit.id, reason: `Only ${gpu?.free ?? 0} MiB VRAM was free at startup.`, at: Date.now() };
          this.log(`[Models] ${target.label} needs about ${fmtMb(target.vramEstimateMb ?? 0)} VRAM; only ${fmtMb(gpu?.free ?? 0)} is free at startup, so ${fit.label} is loaded for this session. The saved selection stays ${target.label}.`);
        }
        await this.load(fit.id);
        this.activeId = fit.id;
        // Keep the file truthful after a normal (non-degraded) startup too.
        await this.persist();
      } catch (e) { this.lastError = e instanceof UserError ? e.message : 'Model load failed.'; this.log(`[Models] ${target.label} could not load: ${this.lastError}`); }
    }
    return this.current();
  }
  progress(fn, phase, extra = {}) { try { fn?.({ phase, ...extra }); } catch {} }
  usableInstalled() { return this.catalog.filter((m) => isUsable(m) && this.installed(m)); }
  languageFits(m, required = 'auto') {
    const language = effectiveLanguage(this, m.id);
    if (required !== 'auto' && language !== 'auto' && language !== required) return false;
    const target = required === 'auto' ? language : required;
    return target === 'auto' || m.languages?.includes(target);
  }
  smallerFit(requested, free) {
    const required = effectiveLanguage(this, requested.id);
    return this.usableInstalled()
      .filter((m) => !m.manualDownload && m.backend === requested.backend && m.id !== requested.id
        && m.vramEstimateMb < requested.vramEstimateMb && fits(m, free, this.vramReserveMb))
      .filter((m) => this.languageFits(m, required))
      .sort((a, b) => b.vramEstimateMb - a.vramEstimateMb)[0];
  }
  // Missing telemetry (e.g. non-NVIDIA Vulkan) is distinct from a reading of zero.
  checkVram(m, gpu) {
    if (!gpu || /^cpu$/i.test(this.device) || !m?.vramEstimateMb) return;
    ensure(validFree(gpu), 'Free GPU memory could not be determined. Check GPU telemetry and retry.');
    ensure(fits(m, gpu.free, this.vramReserveMb),
      `${m.label} needs about ${m.vramEstimateMb} MiB VRAM plus ${this.vramReserveMb} MiB reserve. Only ${gpu.free} MiB is free. Unload the other model or use a smaller quantization.`);
  }
  chooseFit(requested, gpu) {
    if (this.autoDegrade && !/^cpu$/i.test(this.device) && validFree(gpu) && requested?.vramEstimateMb && !fits(requested, gpu.free, this.vramReserveMb)) {
      const smaller = this.smallerFit(requested, gpu.free);
      if (smaller) return smaller;
    }
    this.checkVram(requested, gpu);
    return requested;
  }
  async load(id) {
    const m = modelById(id);
    ensure(m, 'Unknown model.');
    ensure(isUsable(m), `${m.label} is not usable on this machine: ${m.support.reason}`);
    ensure(this.installed(m), `${m.label} is not installed.`);
    const gpu = await this.gpuProbe();
    // A different process may have taken memory since selection.
    this.checkVram(m, gpu);
    this.progress(this.onLoadProgress, 'load', { id, label: m.label });
    let client;
    const started = Date.now();
    if (m.backend === 'speechcpp') {
      ensure(this.exe && existsSync(this.exe), 'The speech.cpp runtime is missing. Run START.cmd to restore it.');
      client = new SpeechWorker({ exe: this.exe, model: this.pathFor(m), device: this.device, label: m.short, log: this.log, env: this.env, expected: { architecture: 'haru', task: 'dialogue' } });
      await client.ready();
    } else if (m.backend === 'moshi') {
      const moshiExe = join(this.moshiDir, (m.tool ?? 'personaplex') + '.exe');
      ensure(existsSync(moshiExe), 'The moshi.cpp runtime is missing. Run START.cmd to restore it.');
      client = new MoshiWorker({
        exe: moshiExe, modelDir: this.dirFor(m), modelRoot: join(this.root, 'models', m.root ?? 'moshi'),
        tool: m.tool ?? 'personaplex', device: this.moshiDevice, context: m.context ?? 1000, label: m.short,
        quantize: m.moshiQuantize,
        log: this.log, env: this.env, spawnImpl: this.spawnImpl, languages: m.languages, voiceCloning: m.capabilities?.voiceCloning === true,
      });
      await client.warm();
    } else if (m.backend === 'torch') {
      ensure(this.python && existsSync(this.python), 'Python runtime missing. Run INSTALL.cmd.');
      client = new TorchBackend({ root: this.root, python: this.python, dir: this.dirFor(m), env: this.env, log: this.log, spawnImpl: this.spawnImpl, ffmpeg: this.ffmpeg });
      await client.load();
    } else throw new UserError('Unsupported backend.');
    this.client = client;
    this.info = client.info ?? (await client.modelInfo?.()) ?? null;
    this.loadedAt = Date.now();
    const gpuAfter = await this.gpuProbe();
    this.loadedUsageMb = gpu && gpuAfter ? Math.max(0, gpuAfter.used - gpu.used) : (m.vramEstimateMb ?? null);
    this.lastError = null;
    const elapsed = Date.now() - started;
    this.loadDurationMs = elapsed;
    return { client, loadMs: elapsed, info: this.info };
  }
  async unload() {
    const c = this.client;
    const before = await this.gpuProbe();
    this.client = null;
    this.info = null;
    if (!c) { this.lastUnload = { before, after: before, released: true, at: Date.now() }; return; }
    try { await (c.unload?.() ?? c.close?.()); } catch {}
    let after = before;
    if (before) {
      for (let i = 0; i < 40; i++) {
        const g = await this.gpuProbe();
        if (!g || g.used <= Math.max(2400, before.used - 1500)) { after = g ?? after; break; }
        after = g;
        await sleep(250);
      }
    }
    const released = !before || !after || before.used - after.used >= 512 || after.used <= 2600;
    this.lastUnload = { before, after, released, at: Date.now() };
    if (!released && this.switching) throw new UserError('The previous model did not release GPU memory. Another GPU process may be holding VRAM; close it and retry.');
  }
  async activate(id, { onProgress, force = false, auto = false, reason = '' } = {}) {
    ensure(!this.switching, 'A model switch is already in progress.');
    const next = modelById(id);
    ensure(next, 'Unknown model.');
    ensure(isUsable(next), `${next.label} is not usable: ${next.support.reason}`);
    ensure(this.installed(next), `${next.label} is not installed yet. Download it first.`);
    if (this.activeId === id && this.client && !force) return { changed: false, model: this.current() };
    const previous = this.activeId;
    const previousWasLoaded = !!this.client;
    this.switching = true;
    this.onLoadProgress = onProgress;
    const started = Date.now();
    let freed = true;
    let fit = next;
    try {
      this.progress(onProgress, 'unload', { from: previous });
      try { await this.unload(); } catch (e) { freed = false; throw e; }
      const gpu = await this.gpuProbe();
      const preferred = auto && this.preferredId ? modelById(this.preferredId) : null;
      const capped = preferred && (next.vramEstimateMb ?? Infinity) > (preferred.vramEstimateMb ?? Infinity);
      fit = this.chooseFit(capped ? preferred : next, gpu);
      if (fit.id !== next.id) {
        const why = reason || `Only ${gpu?.free ?? 0} MiB VRAM was free.`;
        this.log(`[Models] ${next.label} does not fit; loading ${fit.label} instead. The saved selection stays ${next.label}.`);
        this.progress(onProgress, 'degrade', { from: next.id, to: fit.id, label: fit.label, reason: why });
      }
      this.progress(onProgress, 'load', { id: fit.id, label: fit.label });
      const { loadMs, info } = await this.load(fit.id);
      this.activeId = fit.id;
      // A user choice sets the preference; an automatic switch never overwrites it.
      if (!auto || !this.preferredId) this.preferredId = id;
      this.degrade = fit.id !== next.id
        ? { from: next.id, to: fit.id, reason: reason || `Only ${gpu?.free ?? 0} MiB VRAM was free.`, at: Date.now() }
        : (auto && this.preferredId && this.preferredId !== fit.id ? { from: this.preferredId, to: fit.id, reason: reason || 'GPU pressure', at: Date.now() } : null);
      this.switchCount++;
      await this.persist();
      const after = await this.gpuProbe();
      this.progress(onProgress, 'ready', { id: fit.id, label: fit.label });
      return { changed: true, degraded: fit.id !== next.id, requested: id, reason: this.degrade?.reason ?? null, loadMs, totalMs: Date.now() - started, info, model: this.current(), gpu: after };
    } catch (e) {
      const failed = fit?.id ?? id;
      const reasonText = e instanceof UserError ? e.message : 'The new model failed to load.';
      this.log(`[Models] ${next.label} failed to load: ${reasonText}`);
      this.lastError = reasonText;
      this.progress(onProgress, 'rollback', { reason: reasonText });
      let rolledBack = false;
      if (freed && previousWasLoaded && previous && previous !== failed) {
        try {
          await this.unload();
          await this.load(previous);
          this.activeId = previous;
          await this.persist();
          rolledBack = true;
        } catch (e2) { this.lastError += ' Previous model also failed to reload.'; }
      }
      const err = new UserError(`${next.label} could not be loaded. ${reasonText}${rolledBack ? ' The previous model was restored.' : ''}`);
      err.rolledBack = rolledBack;
      throw err;
    } finally {
      this.switching = false;
      this.onLoadProgress = null;
    }
  }
  async setAutoDegrade(on) {
    this.autoDegrade = !!on;
    await this.persist();
    return { autoDegrade: this.autoDegrade };
  }
  // The knobs /api/power persists. Defaults match the historic hardcoded values.
  pressureSettings() {
    return { autoDowngrade: this.autoDegrade, vramReserveMb: this.vramReserveMb, minFreeVramMb: this.minFreeMb, ...this.pressure };
  }
  applyPowerSettings(settings = {}) {
    const int = (v, min, max) => { const n = Math.round(Number(v)); return Number.isFinite(n) && n >= min && n <= max ? n : null; };
    if (typeof settings.autoDowngrade === 'boolean') this.autoDegrade = settings.autoDowngrade;
    if (typeof settings.languageMode === 'string') this.languageMode = settings.languageMode;
    if (settings.modelLanguages) this.modelLanguages = { ...settings.modelLanguages };
    const reserve = int(settings.vramReserveMb, 0, 8192); if (reserve !== null) this.vramReserveMb = reserve;
    const minFree = int(settings.minFreeVramMb, 0, 8192); if (minFree !== null) this.minFreeMb = minFree;
    const util = int(settings.pressureUtilPercent, 0, 100); if (util !== null) this.pressure.pressureUtil = util;
    const free = int(settings.pressureFreeVramMb, 0, 65536); if (free !== null) this.pressure.pressureFreeMb = free;
    const hits = int(settings.pressureHits, 1, 10); if (hits !== null) this.pressure.pressureHits = hits;
    const restore = int(settings.restoreHits, 1, 10); if (restore !== null) this.pressure.restoreHits = restore;
    const down = int(settings.downgradeCooldownMs, 0, 3600000); if (down !== null) this.pressure.downgradeCooldownMs = down;
    const up = int(settings.restoreCooldownMs, 0, 3600000); if (up !== null) this.pressure.restoreCooldownMs = up;
    return this.pressureSettings();
  }
  // Automatic GPU pressure handling. Never runs during a call or a switch.
  // pressure: free VRAM below the reserve (or another app saturating the GPU).
  // calm:     restore the preferred model after sustained headroom.
  async enforceHeadroom({ busy = false, reason = 'heavy GPU load', immediate = false, restore = true, switchModel = null } = {}) {
    if (!this.autoDegrade) return { changed: false, skipped: 'disabled' };
    if (busy) return { changed: false, skipped: 'busy' };
    if (this.switching) return { changed: false, skipped: 'switching' };
    if (!this.client || !this.activeId) return { changed: false, skipped: 'no model' };
    if (this.autoCooldownUntil && Date.now() < this.autoCooldownUntil) return { changed: false, skipped: 'cooldown' };
    const gpu = await this.gpuProbe();
    if (/^cpu$/i.test(this.device)) return { changed: false, skipped: 'cpu' };
    if (!validFree(gpu)) return { changed: false, skipped: 'no gpu telemetry' };
    const current = modelById(this.activeId);
    if (!current) return { changed: false, skipped: 'unknown model' };
    const own = Number.isFinite(this.loadedUsageMb) ? this.loadedUsageMb : current.vramEstimateMb ?? 0;
    const capacity = Math.min(gpu.free + own, Number.isFinite(gpu.total) ? gpu.total : Infinity);
    const pressure = gpu.free < this.minFreeMb || (gpu.util >= this.pressure.pressureUtil && gpu.free < this.pressure.pressureFreeMb);
    if (pressure) {
      this.pressureHits++;
      this.calmHits = 0;
      if (this.pressureHits < (immediate ? 1 : this.pressure.pressureHits)) return { changed: false, pressure: true, pending: true, gpu, active: this.current() };
      const smaller = this.smallerFit(current, capacity);
      if (!smaller) return { changed: false, pressure: true, gpu, reason: 'No smaller installed model fits the remaining VRAM.' };
      const result = await (switchModel ?? ((id, opts) => this.activate(id, opts)))(smaller.id, { auto: true, force: true, reason });
      this.pressureHits = 0;
      this.autoCooldownUntil = Date.now() + this.pressure.downgradeCooldownMs;
      return { ...result, pressure: true, gpu };
    }
    this.pressureHits = 0;
    this.calmHits++;
    if (!restore || !this.preferredId || this.preferredId === this.activeId) return { changed: false, pressure: false, gpu, active: this.current() };
    const preferred = modelById(this.preferredId);
    if (!preferred || !this.installed(preferred)) return { changed: false, pressure: false, gpu };
    if (!this.languageFits(preferred)) return { changed: false, pressure: false, waiting: 'Preferred model does not support the selected language', gpu };
    // Restoring is opt-in per check and needs real headroom after the load, not just a bare fit.
    if (!fits(preferred, capacity, Math.max(this.minFreeMb, this.vramReserveMb))) return { changed: false, pressure: false, waiting: 'VRAM still tight', gpu, active: this.current() };
    if (!immediate && this.calmHits < this.pressure.restoreHits) return { changed: false, pressure: false, pending: true, gpu, active: this.current() };
    const result = await (switchModel ?? ((id, opts) => this.activate(id, opts)))(preferred.id, { auto: true, force: true, reason: 'GPU load cleared' });
    this.calmHits = 0;
    this.autoCooldownUntil = Date.now() + this.pressure.restoreCooldownMs;
    return { ...result, pressure: false, gpu };
  }
  // moshi.cpp ships as a Windows zip. Fetch and verify it before the first
  // moshi model download so /model never installs weights without a runtime.
  async ensureMoshiRuntime(onProgress) {
    const exe = join(this.moshiDir, 'personaplex.exe');
    if (existsSync(exe)) return exe;
    const zip = join(this.root, 'vendor', 'moshi-bin-win-x64-v0.8.0-beta.zip');
    const sha = '30936e020e03d124b4b0887391fbd97580d1a78e774018ab20c92be26b00753c';
    const size = 502773313;
    await mkdir(join(this.root, 'vendor'), { recursive: true });
    if (!existsSync(zip) || statSync(zip).size !== size) {
      this.progress(onProgress, 'runtime', { label: 'moshi.cpp 0.8.0' });
      const res = await this.fetch('https://github.com/Codes4Fun/moshi.cpp/releases/download/v0.8.0-beta/moshi-bin-win-x64-v0.8.0-beta.zip', { redirect: 'follow' });
      if (!res.ok) throw new UserError(`Could not download the moshi.cpp runtime (HTTP ${res.status}).`);
      const buf = Buffer.from(await res.arrayBuffer());
      if (buf.length !== size) throw new UserError('The moshi.cpp runtime download is incomplete. Try again.');
      await writeFile(zip, buf);
    }
    if ((await this.hashFile(zip)) !== sha) throw new UserError('moshi.cpp runtime checksum mismatch. Delete ' + zip + ' and retry.');
    const stage = this.moshiDir + '.extract-' + process.pid;
    await rm(stage, { recursive: true, force: true });
    await mkdir(stage, { recursive: true });
    try {
      await promisify(execFile)('tar', ['-xf', zip, '-C', stage], { windowsHide: true });
      const inner = join(stage, 'moshi-bin-win-x64-v0.8.0-beta');
      ensure(existsSync(join(inner, 'personaplex.exe')), 'Unexpected moshi.cpp archive layout.');
      await rm(this.moshiDir, { recursive: true, force: true });
      await mkdir(join(this.root, 'vendor', 'moshi.cpp-0.8.0'), { recursive: true });
      await rename(inner, this.moshiDir);
    } finally { await rm(stage, { recursive: true, force: true }).catch(() => {}); }
    ensure(existsSync(exe), 'The moshi.cpp runtime could not be installed.');
    return exe;
  }
  async hashFile(path) {
    const h = createHash('sha256');
    for await (const chunk of createReadStream(path)) h.update(chunk);
    return h.digest('hex');
  }
  async downloadFile(m, f, { onProgress, signal } = {}) {
    const dir = this.dirFor(m), dest = join(dir, f.name), part = dest + '.part';
    await mkdir(dirname(dest), { recursive: true });
    if (existsSync(dest)) {
      if (!f.size || statSync(dest).size === f.size) {
        const existing = statSync(dest).size;
        this.progress(onProgress, 'verify', { id:m.id, file:f.name, received:existing, total:f.size || existing, percent:1, bytesPerSecond:0 });
        if (f.sha256 && (await this.hashFile(dest)) !== f.sha256) throw new UserError(`${f.name} exists but failed SHA-256 verification. Move or remove the damaged file before retrying.`);
        return { skipped: true, path: dest, bytes:existing };
      }
      throw new UserError(`${f.name} already exists with an unexpected size. Move or remove it before retrying.`);
    }
    const url = `https://huggingface.co/${f.repo ?? m.repo}/resolve/${m.revision ?? 'main'}/${f.remote ?? f.name}?download=true`;
    let offset = existsSync(part) ? statSync(part).size : 0;
    if (f.size && offset >= f.size) offset = 0;
    let res = await this.fetch(url, { redirect: 'follow', signal, headers: { ...(this.hfToken ? { Authorization: `Bearer ${this.hfToken}` } : {}), ...(offset ? { Range: `bytes=${offset}-` } : {}) } });
    if (offset && res.status !== 206) { offset = 0; await rm(part, { force: true }); res = await this.fetch(url, { redirect: 'follow', signal, headers: this.hfToken ? { Authorization: `Bearer ${this.hfToken}` } : {} }); }
    if (!res.ok) throw new UserError(`Download failed (HTTP ${res.status}) for ${f.name}.`);
    const length = Number(res.headers.get('content-length') ?? 0);
    const total = f.size || (length > 0 ? offset + length : null);
    const fh = await open(part, offset ? 'a' : 'w');
    let received = offset, last = Date.now(), lastBytes = received, speed = 0;
    this.progress(onProgress, 'download', { id:m.id, file:f.name, received, total, percent:total ? received / total : null, bytesPerSecond:0 });
    try {
      for await (const chunk of res.body) {
        let at = 0;
        while (at < chunk.length) {
          const { bytesWritten } = await fh.write(chunk, at, chunk.length - at);
          if (!bytesWritten) throw new UserError(`Writing ${f.name} made no progress.`);
          at += bytesWritten;
        }
        received += chunk.length;
        const now = Date.now();
        if (now - last > 500) { speed = (received - lastBytes) / ((now - last) / 1000); last = now; lastBytes = received; this.progress(onProgress, 'download', { id: m.id, file: f.name, received, total, percent: total ? received / total : null, speed, bytesPerSecond: speed }); }
      }
    } finally { await fh.close(); }
    if (f.size && received !== f.size) { await rm(part, { force: true }); throw new UserError(`${f.name} download is incomplete (${received}/${f.size} bytes). Try again; resumable data was kept only when the size matched.`); }
    this.progress(onProgress, 'verify', { id: m.id, file: f.name, received, total, percent: total ? received / total : null, bytesPerSecond: 0 });
    const digest = f.sha256 ? await this.hashFile(part) : null;
    if (f.sha256 && digest !== f.sha256) { await rm(part, { force: true }); throw new UserError(`${f.name} failed SHA-256 verification (received ${digest}). Retry the download.`); }
    await rename(part, dest);
    return { path: dest, bytes: received };
  }
  async downloadFiles(m, { onProgress, signal } = {}) {
    ensure(Array.isArray(m.files) && m.files.length > 0, 'This model has no downloadable files.');
    const files = m.files;
    const knownTotal = files.length > 0 && files.every(f => Number.isFinite(f.size) && f.size > 0);
    const total = knownTotal ? files.reduce((sum, f) => sum + f.size, 0) : null;
    let completed = 0;
    for (let index = 0; index < files.length; index++) {
      const file = files[index];
      const report = p => {
        const received = completed + (Number(p.received) || 0);
        // If only the last file remains, its HTTP length completes the total.
        const effectiveTotal = total ?? (index === files.length - 1 && p.total > 0 ? completed + p.total : null);
        this.progress(onProgress, p.phase, { id:m.id, file:file.name, fileIndex:index+1, fileCount:files.length,
          received, total:effectiveTotal, percent:effectiveTotal ? Math.min(1,received/effectiveTotal) : null,
          currentFileReceived:p.received ?? null, currentFileTotal:p.total ?? null,
          bytesPerSecond:p.bytesPerSecond ?? 0 });
      };
      report({phase:'download',received:0,total:file.size ?? null,bytesPerSecond:0});
      const result = await this.downloadFile(m, file, { onProgress:report, signal });
      completed += result.bytes ?? file.size ?? 0;
    }
  }
  async install(id, { onProgress, signal } = {}) {
    ensure(!this.switching, 'A model switch is in progress.');
    const m = modelById(id);
    ensure(m, 'Unknown model.');
    ensure(isDownloadable(m), `${m.label} cannot be downloaded: ${m.support.reason}`);
    if (this.installed(m)) { this.progress(onProgress, 'installed', { id, label: m.label }); return { installed: true, reused: true, model: m }; }
    if (m.backend === 'moshi') await this.ensureMoshiRuntime(onProgress);
    await this.checkDownloadSpace(m);
    await this.downloadFiles(m, { onProgress, signal });
    ensure(this.installed(m), `${m.label} files are incomplete after download.`);
    this.progress(onProgress, 'installed', { id, label: m.label });
    return { installed: true, reused: false, model: m };
  }
  async checkDownloadSpace(m) {
    const remaining = m.files.reduce((bytes, file) => {
      if (!file.size || this.fileOk(m, file)) return bytes;
      const partial = statSync(join(this.dirFor(m), file.name) + '.part', { throwIfNoEntry: false })?.size ?? 0;
      return bytes + file.size - (partial < file.size ? partial : 0);
    }, 0);
    const need = remaining * 1.1;
    try { const s = await statfs(this.root); if (s.bavail * s.bsize < need) throw new UserError(`Not enough free disk space. Need about ${fmtMb(need / 1024 / 1024)}.`); } catch (e) { if (e instanceof UserError) throw e; }
  }
  async remove(id) {
    ensure(!this.switching, 'A model switch is in progress.');
    const m = modelById(id);
    ensure(m, 'Unknown model.');
    ensure(this.activeId !== id, 'Switch to another model before removing this one.');
    await rm(this.dirFor(m), { recursive: true, force: true });
    if (this.preferredId === id) { this.preferredId = this.activeId; this.degrade = null; await this.persist(); }
    return { removed: true };
  }
  async benchmark(id, { bytes, card, personality, voice, frames = 60 } = {}) {
    ensure(this.activeId === id && this.client, 'Benchmark can only run on the loaded model.');
    ensure(typeof this.client.benchmark === 'function', 'This backend does not support benchmarking.');
    const gpuBefore = await gpuMemory();
    const result = await this.client.benchmark({ bytes, card, personality, voice, frames, gpu: gpuMemory });
    const all = await this.benchmarks();
    all[id] = { ...result, measuredAt: new Date().toISOString(), gpuBefore, gpuAfter: await gpuMemory() };
    await mkdir(this.dataDir, { recursive: true });
    await writeFile(this.benchFile, JSON.stringify(all, null, 2));
    return all[id];
  }
  current() {
    const m = modelById(this.activeId);
    const preferred = modelById(this.preferredId);
    const degraded = this.degrade && this.degrade.to === this.activeId ? { ...this.degrade, fromLabel: modelById(this.degrade.from)?.label ?? this.degrade.from, toLabel: m?.label ?? this.degrade.to } : null;
    return { id: this.activeId, label: m?.label ?? 'None', backend: m?.backend ?? null, quantization: m?.quantization ?? null, loaded: !!this.client, switching: this.switching, loadMs: this.loadDurationMs ?? null, info: this.info, lastError: this.lastError, gpu: this.gpu ?? null, lastUnload: this.lastUnload ?? null, preferredId: this.preferredId, preferredLabel: preferred?.label ?? null, degraded, autoDegrade: this.autoDegrade, vramReserveMb: this.vramReserveMb };
  }
  async list() {
    const bench = await this.benchmarks();
    return this.catalog.map((m) => ({
      ...m,
      installed: this.installed(m),
      active: m.id === this.activeId,
      loaded: m.id === this.activeId && !!this.client,
      sizeOnDisk: this.installedSize(m),
      benchmark: bench[m.id] ?? null,
    }));
  }
  async detail(id) {
    const list = await this.list();
    return list.find((m) => m.id === id) ?? null;
  }
  async health() {
    const gpu = await gpuMemory();
    this.gpu = gpu;
    let ready = false;
    if (this.client) { try { ready = (await this.client.ready()).ready === true; } catch { ready = false; } }
    return { ready, active: this.current(), gpu, switching: this.switching };
  }
  requireClient() {
    ensure(this.client, this.lastError ? `The selected model is not loaded: ${this.lastError} Open /model to retry or choose another model.` : 'No model is loaded. Open /model to choose one.');
    ensure(!this.switching, 'A model switch is in progress. Try again when it finishes.');
    return this.client;
  }
}
export { fmtMb };
