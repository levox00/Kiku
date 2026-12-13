// Local, opt-in Drama 3 storage. Only drive letters and free space reach Studio.
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {mkdir,readFile,realpath,rename,writeFile} from 'node:fs/promises';
import {join,win32} from 'node:path';
import {promisify} from 'node:util';
import {DRAMA3,DRAMA3_CONFIG,dramaEnv} from '../src/models/drama3-tts.js';

const run = promisify(execFile);
const GiB = 1024**3;
const inventory = `
$ErrorActionPreference = 'Stop'
$ssds = @(Get-PhysicalDisk | Where-Object { $_.MediaType -eq 'SSD' -and $_.HealthStatus -eq 'Healthy' })
$disks = @(Get-Disk)
$partitions = @(Get-Partition)
$results = foreach ($v in Get-Volume) {
  if (!$v.DriveLetter -or $v.DriveType -ne 'Fixed') {continue}
  $part = @($partitions | Where-Object { $_.DriveLetter -eq $v.DriveLetter })
  if ($part.Count -ne 1) {continue}
  $disk = @($disks | Where-Object { $_.Number -eq $part[0].DiskNumber })
  if ($disk.Count -ne 1 -or !$disk[0].UniqueId -or $disk[0].IsOffline -or $disk[0].IsReadOnly) {continue}
  if ($disk[0].BusType -notin @('NVMe','SATA','ATA','SAS')) {continue}
  if (!($ssds | Where-Object { $_.UniqueId -eq $disk[0].UniqueId })) {continue}
  [pscustomobject]@{letter=[string]$v.DriveLetter; disk=$disk[0].Number; free=$v.SizeRemaining; uid=$disk[0].UniqueId}
}
ConvertTo-Json -Compress -InputObject @($results)`;

function letterOf(path) {
  return /^([a-z]):[\\/]/i.exec(path)?.[1].toUpperCase();
}

export function candidates(rows, source) {
  const primary = rows.find(row=>row.letter===letterOf(source));
  if (!primary) return [];
  const found = new Set([primary.uid]);
  return rows.filter(r=>r.disk!==primary.disk && r.uid && /^[A-Z]$/.test(r.letter) &&
      Number.isFinite(r.free) && r.free >= 22*GiB+40*256*32)
    .sort((a,b)=>b.free-a.free)
    .filter(r=>!found.has(r.uid) && found.add(r.uid));
}

export async function discover(weights) {
  if (process.platform !== 'win32') return [];
  const powershell=join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe');
  const {stdout}=await run(powershell,['-NoProfile','-NonInteractive','-Command',inventory],
    {windowsHide:true,timeout:20000});
  return candidates(JSON.parse(stdout),await realpath(weights));
}

async function prepare(runtime, dataDir, letter) {
  const profilePath=join(dataDir,DRAMA3_CONFIG);
  const original=await readFile(profilePath,'utf8');
  const profile=JSON.parse(original);
  if (profile.revision!==DRAMA3.revision || profile.python!==runtime.python ||
      JSON.stringify(profile.paths)!==JSON.stringify(runtime.paths) ||
      (profile.weights && profile.weights!==runtime.weights) || runtime.issue() || runtime.stripeCount) {
    throw new Error('Review the local Drama 3 registration.');
  }
  const base=process.env.LOCALAPPDATA;
  const folder=letterOf(base)===letter ? join(base,'Kiku','Drama3','ssd') : win32.join(letter+':\\','Kiku-SSD-Cache');
  await mkdir(folder,{recursive:true});
  if (letterOf(await realpath(folder))!==letter) throw new Error('Cache location changed.');
  const {stdout}=await run(runtime.python,['-B','-P',runtime.script,'--prepare-ssd',runtime.weights,folder],
    {env:dramaEnv(runtime.paths),windowsHide:true});
  const paths=JSON.parse(stdout);
  if (!Array.isArray(paths) || paths.length!==1 || letterOf(paths[0])!==letter ||
      !paths[0].endsWith('.stripe') || original!==await readFile(profilePath,'utf8')) {
    throw new Error('Storage configuration changed.');
  }
  const temp=profilePath+'.'+randomUUID();
  await writeFile(temp,JSON.stringify({...profile,stripes:paths},null,2),{flag:'wx',mode:0o600});
  await rename(temp,profilePath);
}

export class DramaStorage {
  #targets=[];
  #state='idle';
  constructor(voices, detect=discover, create=prepare) {
    Object.assign(this,{voices,detect,create});
  }
  get busy() {return this.#state==='preparing';}
  view() {
    const runtime=this.voices.drama;
    if (runtime.stripeCount || runtime.issue()) return null;
    if (this.#state==='idle') void this.scan();
    return {state:this.#state, offers:this.#targets.map(({letter,free})=>({letter,freeGiB:Math.floor(free/GiB)}))};
  }
  async scan() {
    if (this.busy || this.#state==='checking') return;
    this.#state='checking';
    this.#targets=[];
    try {
      this.#targets=await this.detect(this.voices.drama.weights);
      this.#state='ready';
    } catch {this.#state='failed';}
  }
  dismiss() {
    if (this.#state==='ready') {this.#state='dismissed';this.#targets=[];}
  }
  async approve(letter) {
    const runtime=this.voices.drama;
    const target=this.#targets.find(row=>row.letter===letter);
    if (!target || this.#state!=='ready' || this.voices.state.model!==DRAMA3.voiceId ||
        runtime.stripeCount || runtime.issue()) throw new Error('Check SSDs again.');
    this.#state='preparing';
    this.#targets=[];
    try {
      // A drive letter alone is not consent for a replacement device.
      const current=await this.detect(runtime.weights);
      if (!current.some(row=>row.uid===target.uid && row.letter===letter))
        throw new Error('The selected SSD changed.');
      await this.create(runtime,this.voices.dataDir,letter);
      this.voices.reloadDrama();
      this.#state='ready';
    } catch {
      this.#state='failed';
      throw new Error('Could not prepare the cache. Check the drive and free space. The model drive stays available.');
    }
  }
}
