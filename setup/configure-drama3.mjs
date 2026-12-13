// Bind a trusted, separately installed Fish Speech checkout to this Studio profile.
// No package installation, model download, or Discord connection occurs here.
import {spawnSync} from 'node:child_process';
import {createHash, randomUUID} from 'node:crypto';
import {createReadStream, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync} from 'node:fs';
import {resolve, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {parseArgs} from 'node:util';
import {DRAMA3, DRAMA3_CONFIG, LOCAL_FISH, S2PRO, S2PRO_CONFIG, dramaEnv} from '../src/models/drama3-tts.js';

const root = fileURLToPath(new URL('../',import.meta.url));
const {values} = parseArgs({options:{
  python:{type:'string'}, fish:{type:'string'}, weights:{type:'string'},
  model:{type:'string',default:DRAMA3.voiceId}, codec:{type:'string'},
  packages:{type:'string',multiple:true}, data:{type:'string'},
  ssd:{type:'string',multiple:true},
}});
const model = LOCAL_FISH.find(m=>m.voiceId===values.model);
if (!model) throw new Error('Choose --model drama-3 or --model s2-pro.');
if (values.ssd && (model!==DRAMA3 || values.ssd.length>2 || !values.weights))
  throw new Error('Use one or two --ssd folders with --model drama-3 and --weights.');
if (values.codec && (model!==S2PRO || !values.weights))
  throw new Error('Use --codec only with --model s2-pro and --weights.');
const data = resolve(values.data || process.env.HARU_DATA_DIR || join(root,'data','companion-studio'));
const python = resolve(values.python || join(root,'.venv-drama3',process.platform==='win32'?'Scripts/python.exe':'bin/python'));
const paths = [...(values.packages || []),values.fish || join(root,'vendor','fish-speech')].map(p=>resolve(p));
if (![python,...paths].every(p=>existsSync(p)) || !existsSync(join(paths.at(-1),'fish_speech','models','text2semantic','fish_omni','generate.py'))) {
  throw new Error('Provide --python and --fish for your local Python and Fish Speech checkout. See VOICE-MODELS.md.');
}
const script = model===S2PRO ? 's2pro_worker.py' : 'drama3_worker.py';
const probe = spawnSync(python,['-B','-P',join(root,'setup',script),'--check'],
  {env:dramaEnv(paths),stdio:'inherit',windowsHide:true,timeout:90000});
if (probe.status !== 0) throw new Error('Fish Speech runtime check failed. Studio settings unchanged.');

const profile = {revision:model.revision,python,paths};
const dest = join(data,model===S2PRO ? S2PRO_CONFIG : DRAMA3_CONFIG);
if (model===DRAMA3 && existsSync(dest)) {
  let prior;
  try { prior=JSON.parse(readFileSync(dest,'utf8')); } catch {}
  if(prior?.revision===model.revision && Array.isArray(prior.stripes) && prior.stripes.some(p=>typeof p==='string' && existsSync(p))){
    if(values.ssd)throw new Error('A cache is already registered. Review the existing cache before preparing another one.');
    profile.stripes=prior.stripes;
  }
}
if (values.weights) {
  // A separate read-only location bypasses the normal Models download verifier.
  profile.weights = resolve(values.weights);
  if (values.codec) profile.codec=resolve(values.codec);
  for (const file of model.files) {
    const hash = createHash('sha256');
    const source = file.name==='codec.pth' && profile.codec ? profile.codec : join(profile.weights,file.name);
    for await (const chunk of createReadStream(source,{highWaterMark:4*1024*1024})) hash.update(chunk);
    if (hash.digest('hex') !== file.sha256) throw new Error(file.name+' failed SHA-256 verification. Studio settings unchanged.');
    console.log('Verified',file.name);
  }
}
mkdirSync(data,{recursive:true});
if (values.ssd) {
  console.log('Preparing and verifying 20 GiB of extra local Drama 3 data. Keep the original weights.');
  const prepared = spawnSync(python,['-B','-P',join(root,'setup',script),'--prepare-ssd',profile.weights,...values.ssd.map(p=>resolve(p))],
    {env:dramaEnv(paths),stdio:['ignore','pipe','inherit'],encoding:'utf8',windowsHide:true});
  if (prepared.status !== 0) throw new Error('SSD preparation failed. Studio settings unchanged.');
  profile.stripes = JSON.parse(prepared.stdout);
  for(const path of profile.stripes) console.log('Verified local cache',path);
}
const tmp = dest+'.'+randomUUID();
writeFileSync(tmp,JSON.stringify(profile,null,2),{flag:'wx',mode:0o600});
renameSync(tmp,dest);
console.log(model.label+' runtime configured. Restart Studio and the bot to refresh the model library.');
