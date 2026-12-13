import { isDownloadable, isUsable } from './models/catalog.js';

// A single background job for model downloads and live-backend benchmarks.
// Calls never run model operations on the control bridge request thread.
export class ModelJobs {
  constructor({ manager, benchmark, isBusy = () => false, blockAll = () => false, extraModels = [], installExtra = null, loadExtra = null, disableExtra = null } = {}) {
    this.manager = manager;
    this.benchmark = benchmark;
    this.isBusy = isBusy;
    this.blockAll = blockAll;
    this.extraModels = extraModels;
    this.installExtra = installExtra;
    this.loadExtra = loadExtra;
    this.disableExtra = disableExtra;
    this.job = null;
  }
  status() { return this.job ? { ...this.job } : { running: false }; }
  start(action, id) {
    if (this.blockAll()) throw new Error('Wait until the voice test finishes.');
    if (!['download', 'benchmark', 'load', 'disable'].includes(action)) throw new Error('Unknown model action.');
    const model = this.manager.catalog.find(m => m.id === id) ?? this.extraModels.find(m => m.id === id);
    if (!model) throw new Error('Unknown model.');
    if (!(action === 'download' ? isDownloadable(model) : isUsable(model))) throw new Error(model.support?.reason || 'This runtime is not supported.');
    if (this.job?.running || this.manager.switching) throw new Error('Another model operation is running.');
    if (action === 'load' && (!this.extraModels.includes(model) || !this.loadExtra)) throw new Error('This model has no load adapter.');
    if (action === 'disable' && (!this.extraModels.includes(model) || !this.disableExtra)) throw new Error('This model has no disable adapter.');
    if (action !== 'download' && this.isBusy(action,model)) throw new Error(action==='benchmark'?'End the call or preview before benchmarking.':'Wait for the current model operation or preview to finish.');
    if (action === 'benchmark' && !this.extraModels.includes(model) && (!this.manager.client || this.manager.activeId !== id)) throw new Error('Load this model before benchmarking.');
    this.job = { action, id, label: model.label, running: true, phase: action, started: Date.now() };
    const job = this.job;
    const progress = (p) => { if (this.job === job) Object.assign(job, p, { action, id, running: true, ...(action === 'download' ? { label: model.label } : {}) }); };
    // Defer work until after the bridge replies, but reserve the job immediately.
    Promise.resolve().then(() => action === 'download' ? (this.extraModels.includes(model) ? this.installExtra(model, progress) : this.manager.install(id, { onProgress: progress })) : action === 'load' ? this.loadExtra(model) : action === 'disable' ? this.disableExtra(model) : this.benchmark(id))
      .then(result => { Object.assign(job, { running: false, phase: 'done', result: action === 'benchmark' ? result : null, finished: Date.now() }); })
      .catch(error => { Object.assign(job, { running: false, phase: 'error', error: String(error?.message ?? error).slice(0, 300), finished: Date.now() }); });
    return this.status();
  }
}
