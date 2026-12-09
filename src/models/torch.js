import { spawn } from 'node:child_process';
import { HaruClient } from '../haru.js';
import { ensure, UserError } from '../store.js';
import { captureHaruPreview } from '../preview.js';
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
export class TorchBackend {
  constructor({ root, python, dir, env, ffmpeg = 'ffmpeg', log = console.log, spawnImpl = spawn, baseURL = 'http://127.0.0.1:8998' }) {
    Object.assign(this, { root, python, dir, env, ffmpeg, log, spawnImpl, baseURL });
    this.kind = 'torch';
    this.haru = new HaruClient({ baseURL });
    this.info = null;
    this.p = null;
    this.tail = '';
  }
  async load() {
    ensure(!this.p, 'PyTorch backend is already running.');
    const env = { ...this.env };
    this.p = this.spawnImpl(this.python, ['-u', '-m', 'haru.server', '--model', this.dir, '--device', 'cuda', '--host', '127.0.0.1', '--port', '8998', '--codec-backend', 'torch', '--max-sessions', '1'], { cwd: this.root, env, stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true, shell: false });
    let ended = null;
    this.p.once('exit', (code) => { ended = code ?? 'signal'; });
    this.p.stderr.setEncoding('utf8');
    this.p.stderr.on('data', (d) => { this.tail = (this.tail + d).slice(-4000); });
    this.p.stdout.setEncoding('utf8');
    this.p.stdout.on('data', () => {});
    for (let n = 0; n < 240; n++) {
      if (ended !== null) throw new UserError(`The PyTorch Haru server stopped during startup (exit ${ended}). Check the console output.`);
      try {
        const r = await fetch(this.baseURL + '/api/ready', { signal: AbortSignal.timeout(2000), redirect: 'error' });
        if (r.ok && (await r.json()).ready === true) {
          this.info = { architecture: 'haru', backend: 'torch', device: 'cuda', sample_rate: 24000 };
          return this;
        }
      } catch {}
      await sleep(2500);
    }
    throw new UserError('The PyTorch Haru server never became ready. It may not fit in VRAM; open /model and switch to a GGUF quantization.');
  }
  ready() { return this.haru.ready(); }
  session(args) { return this.haru.session(args); }
  preview(args) { return captureHaruPreview({ ...args, haru: this.haru, ffmpeg: this.ffmpeg }); }
  async unload() {
    const p = this.p;
    this.p = null;
    if (!p) return;
    try {
      await new Promise((ok) => {
        let done = false;
        const finish = () => { if (!done) { done = true; ok(); } };
        p.once('exit', finish);
        try { this.spawnImpl('taskkill', ['/PID', String(p.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' }); } catch { try { p.kill('SIGKILL'); } catch {} }
        setTimeout(finish, 4000).unref?.();
      });
    } catch {}
  }
  async close() { await this.unload(); }
}