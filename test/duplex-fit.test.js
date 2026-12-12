import test from 'node:test';
import assert from 'node:assert/strict';
import { ModelManager } from '../src/models/manager.js';
import { modelById } from '../src/models/catalog.js';

const haru = modelById('haru-q6');
const persona = modelById('personaplex');

function fixture(gpu, options = {}) {
  const mgr = new ModelManager({ root: '.', env: {}, log() {}, gpuProbe: async () => gpu, ...options });
  mgr.installed = () => true;
  mgr.persist = async () => assert.fail('Unexpected state write');
  mgr.readState = async () => ({ preferred: haru.id, autoDegrade: true });
  return mgr;
}

test('startup applies the saved power profile before selecting or loading a duplex model', async () => {
  const mgr = fixture({ free: haru.vramEstimateMb + 1023 });
  const current = await mgr.init({ power: { autoDowngrade: false, vramReserveMb: 1024 } });
  assert.equal(current.loaded, false);
  assert.equal(current.autoDegrade, false);
  assert.match(current.lastError, /1024 MiB reserve/);
  assert.equal(current.preferredId, haru.id);
});

test('duplex checks the reserve twice, accepting an exact fit but rejecting a drop of one MiB before load', async () => {
  const gpu = { free: haru.vramEstimateMb + 512 };
  const mgr = fixture(gpu);
  assert.equal(mgr.chooseFit(haru, gpu), haru);
  // There is deliberately no executable. This boundary succeeds through the final memory check.
  await assert.rejects(mgr.load(haru.id), /speech\.cpp runtime is missing/);
  gpu.free--;
  await assert.rejects(mgr.load(haru.id), /512 MiB reserve/);
  mgr.applyPowerSettings({ autoDowngrade: false, vramReserveMb: 0 });
  gpu.free = haru.vramEstimateMb;
  assert.equal(mgr.chooseFit(haru, gpu), haru);
  gpu.free--;
  await assert.rejects(mgr.load(haru.id), /0 MiB reserve/);
});

test('zero free VRAM is not missing telemetry and malformed readings cannot approve a GPU load', async () => {
  const gpu = { free: 0 };
  const mgr = fixture(gpu);
  assert.throws(() => mgr.chooseFit(haru, gpu), /Only 0 MiB/);
  await assert.rejects(mgr.load(haru.id), /Only 0 MiB/);
  assert.equal(mgr.chooseFit(haru, null), haru);
  assert.equal(fixture(gpu, { device: 'cpu' }).chooseFit(haru, gpu), haru);
  assert.equal(fixture(gpu, { env: { HARU_VRAM_RESERVE_MB: '0' } }).vramReserveMb, 0);
  gpu.free = NaN;
  await assert.rejects(mgr.load(haru.id), /telemetry/);
});

test('a language change can prevent automatic restore without erasing the preference', async () => {
  const mgr = fixture({ free: 9000 });
  Object.assign(mgr, { activeId: 'moshika', preferredId: persona.id, client: {} });
  const check = () => mgr.enforceHeadroom({ immediate: true, switchModel: async id => ({ changed: true, id }) });
  mgr.applyPowerSettings({ languageMode: 'de' });
  assert.match((await check()).waiting, /language/);
  assert.equal(mgr.preferredId, persona.id);
  mgr.applyPowerSettings({ modelLanguages: { [persona.id]: 'en' } });
  assert.equal((await check()).id, persona.id);
});

test('automatic fallback respects explicit language and reserve at selection and under pressure', async () => {
  const gpu = { free: 6500 };
  const mgr = fixture(gpu);
  const candidate = (id, languages, vramEstimateMb) => ({ ...haru, id, languages, vramEstimateMb });
  mgr.catalog = [haru, candidate('too-large', ['de'], 5989), candidate('english', ['en'], 5988),
    candidate('overridden', ['en', 'de'], 5700), candidate('german', ['de'], 5600)];
  assert.equal(mgr.chooseFit(haru, gpu).id, 'english');
  mgr.applyPowerSettings({ languageMode: 'de', modelLanguages: { overridden: 'en' } });
  assert.equal(mgr.chooseFit(haru, gpu).id, 'german');
  Object.assign(mgr, { activeId: haru.id, client: {}, loadedUsageMb: 6000 });
  gpu.free = 500;
  const switchModel = async id => ({ changed: true, id });
  assert.equal((await mgr.enforceHeadroom({ immediate: true, switchModel })).id, 'german');
});

test('restoring the preferred model leaves the larger of the reserve and pressure floor free', async () => {
  for (const [vramReserveMb, minFreeVramMb] of [[2048, 1024], [1024, 2048]]) {
    const gpu = { free: haru.vramEstimateMb + 2048 - persona.vramEstimateMb - 1 };
    const mgr = fixture(gpu);
    mgr.applyPowerSettings({ vramReserveMb, minFreeVramMb });
    Object.assign(mgr, { activeId: persona.id, preferredId: haru.id, client: {}, loadedUsageMb: persona.vramEstimateMb });
    const check = () => mgr.enforceHeadroom({ immediate: true, switchModel: async id => ({ changed: true, id }) });
    assert.equal((await check()).waiting, 'VRAM still tight');
    gpu.free++;
    assert.equal((await check()).id, haru.id);
  }
});
