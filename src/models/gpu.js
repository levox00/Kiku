import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
const run = promisify(execFile);
// temperature.gpu is appended last so old drivers that do not report it simply
// print [N/A]; the probe must never fail because of one missing field.
const QUERY = 'memory.total,memory.used,memory.free,utilization.gpu,temperature.gpu';
export function parseGpuLine(line) {
  const raw = String(line ?? '').trim();
  if (!raw) return null;
  const [total, used, free, util, temp] = raw.split(',').map((v) => Number(v.trim()));
  if (!Number.isFinite(total) || total <= 0) return null;
  return { total, used, free, util, temp: Number.isFinite(temp) ? temp : null };
}
export async function gpuMemory() {
  try {
    const { stdout } = await run('nvidia-smi', ['--query-gpu=' + QUERY, '--format=csv,noheader,nounits'], { timeout: 5000, windowsHide: true });
    return parseGpuLine(String(stdout).trim().split(/\r?\n/)[0]);
  } catch { return null; }
}
export function gpuSampler(intervalMs = 750) {
  let timer = null; const samples = [];
  const read = async () => { const g = await gpuMemory(); if (g) samples.push(g); return g; };
  return {
    samples,
    start() { if (timer) return; read(); timer = setInterval(read, intervalMs); timer.unref?.(); },
    async stop() { if (timer) { clearInterval(timer); timer = null; } await read(); return samples; },
  };
}
