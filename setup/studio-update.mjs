// The menu shortcut, KIKU-CONTROL.cmd and the audio worker share this path.
// Build away from the live installation. Only a confirmed restart may switch it.
import {spawn, spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {writeFileSync,existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync} from 'node:fs';
import {dirname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {createInterface} from 'node:readline';
import {safeEnv} from './config.mjs';
import {acquireLauncherLock} from './studio-session.mjs';
import {backupProfile} from './studio-profile.mjs';

const repo='levox00/Kiku';
const remote='https://github.com/'+repo+'.git';
const binary='control/target/debug/kiku-studio.exe';
const gateway='bot/target/release/kiku-bot.exe';
const brain='Brain_Cascade_Starter/target/release/brain-cascade.exe';
const packaged=join('setup','installed-package.txt');
const project=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const sha=/^[a-f0-9]{40}$/;
const version=/^v(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})$/;
const fail=code=>{throw Object.assign(new Error(code),{updateCode:code});};
const env={...safeEnv(),GIT_TERMINAL_PROMPT:'0',GCM_INTERACTIVE:'Never'};
const win=process.platform==='win32';
const system=name=>win?join(process.env.SystemRoot,'System32',name+'.exe'):name;

export function newer(tag,current){
  for(const s of [tag,current])if(typeof s!=='string'||!version.test(s))fail('release');
  const a=tag.slice(1).split('.').map(Number), b=current.slice(1).split('.').map(Number);
  for(let i=0;i<3;i++)if(a[i]!==b[i])return a[i]>b[i];
  return false;
}

export async function latest(current,request=fetch){
  const res=await request('https://api.github.com/repos/'+repo+'/releases/latest',{
    headers:{Accept:'application/vnd.github+json','User-Agent':'Kiku-Studio'},redirect:'error',signal:AbortSignal.timeout(12000),
  }).catch(()=>fail('network'));
  if(!res.ok)fail('network');
  const r=await res.json();
  if(r.draft!==false || r.prerelease!==false || r.html_url!=='https://github.com/'+repo+'/releases/tag/'+r.tag_name)fail('release');
  if(!newer(r.tag_name,current))return null;
  const name='Kiku-Studio-Setup-'+r.tag_name+'.exe';
  const installer=r.assets?.find(asset=>asset.name===name);
  return {tag:r.tag_name,commit:sha.test(r.target_commitish)?r.target_commitish:null,installer};
}

export async function downloadInstaller(dir,release,request=fetch){
  const {tag,installer}=release;
  const name='Kiku-Studio-Setup-'+tag+'.exe';
  const url='https://github.com/'+repo+'/releases/download/'+tag+'/'+name;
  if(!version.test(tag)||installer?.name!==name||installer.browser_download_url!==url||
    !Number.isSafeInteger(installer.size)||installer.size<2||installer.size>256*1024*1024||
    !/^sha256:[a-f0-9]{64}$/.test(installer.digest))fail('release');
  const res=await request(url,{signal:AbortSignal.timeout(180000)}).catch(()=>fail('network'));
  if(!res.ok||!res.body)fail('network');
  const hash=createHash('sha256'),parts=[];
  let total=0;
  for await(const part of res.body){
    total+=part.length;
    if(total>installer.size)fail('release');
    hash.update(part);parts.push(part);
  }
  if(total!==installer.size||'sha256:'+hash.digest('hex')!==installer.digest)fail('release');
  const bytes=Buffer.concat(parts);
  if(bytes[0]!==77||bytes[1]!==90)fail('release');
  const path=join(dir,name);
  writeFileSync(path,bytes,{flag:'wx'});
  return {path,digest:installer.digest};
}

function run(cwd,exe,args,code,timeout=90000){
  const child=spawnSync(exe,args,{cwd,env,encoding:'utf8',windowsHide:true,timeout,maxBuffer:8*1024*1024});
  if(child.error||child.status!==0)fail(code);
  return child.stdout.trim();
}
const git=(cwd,...args)=>run(cwd,'git',args,'git');
const head=root=>git(root,'rev-parse','HEAD');

export function clean(root){
  if(git(root,'rev-parse','--show-prefix') || git(root,'branch','--show-current')!=='main' ||
     !['https://github.com/levox00/Kiku','https://github.com/levox00/Kiku.git','git@github.com:levox00/Kiku.git'].includes(git(root,'remote','get-url','origin')))fail('checkout');
  if(git(root,'status','--porcelain','--untracked-files=no','--ignore-submodules=none'))fail('changes');
  return head(root);
}

export function build(root){
  const rustup=win && join(process.env.USERPROFILE,'.cargo','bin','rustup.exe');
  for(const crate of ['control','bot','Brain_Cascade_Starter']){
    const args=['build','--locked','--manifest-path',crate+'/Cargo.toml','--target-dir',crate+'/target'];
    if(crate!=='control')args.push('--release');
    if(rustup && existsSync(rustup))run(root,rustup,['run','stable','cargo',...args],'build',1800000);
    else run(root,'cargo',args,'build',1800000);
  }
  for(const name of [binary,gateway,brain,'setup/studio-update.mjs','setup/studio-profile.mjs']){
    if(!statSync(join(root,name)).isFile())fail('build');
  }
}

function dependencies(dir){
  const npm=join(dirname(process.execPath),'node_modules','npm','bin','npm-cli.js');
  run(dir,process.execPath,[npm,'ci','--no-fund','--no-audit'],'dependencies',600000);
  run(dir,process.execPath,['setup/check-node.mjs','deps'],'dependencies');
}

export function stage(root,dir,release,progress,compile=build,install=dependencies){
  const before=clean(root);
  progress('fetch');
  // Use the official remote explicitly. Never merge an arbitrary remote branch
  // or a previously cached local tag. Bind the fetched commit to the release.
  if(!release.commit || !sha.test(release.commit) || !version.test(release.tag))fail('release');
  git(root,'fetch','--no-tags','--no-recurse-submodules',remote,'refs/tags/'+release.tag);
  const target=git(root,'rev-parse','FETCH_HEAD^{commit}');
  if(target!==release.commit)fail('release');
  run(root,'git',['merge-base','--is-ancestor',before,target],'checkout');
  return prepare(root,dir,before,target,release.tag,progress,compile,install);
}

export function prepare(root,dir,before,target,tag,progress,compile,install){
  const src=join(dir,'src'),archive=join(dir,'release.tar');
  mkdirSync(src);
  git(root,'archive','--format=tar','--output='+archive,target);
  run(src,system('tar'),['-xf',archive],'archive');
  const read=(where,file)=>JSON.parse(readFileSync(join(where,file),'utf8'));
  if('v'+read(src,'package.json').version!==tag)fail('release');
  const lock=where=>{
    const v=read(where,'package-lock.json');
    delete v.version;
    if(v.packages?.[''])delete v.packages[''].version;
    return JSON.stringify(v);
  };
  const modules=before===target||lock(root)!==lock(src)||!existsSync(join(root,'node_modules'));
  if(modules){progress('dependencies'); install(src);}
  progress('build');
  compile(src);
  if(clean(root)!==before)fail('changes');
  return {root,dir,src,before,target,modules};
}

export function activate({root,dir,src,before,target,modules}){
  if(clean(root)!==before)fail('changes');
  const restore=[];
  try {
    const names=[binary,gateway,brain];
    if(modules)names.unshift('node_modules');
    for(const name of names){
      const live=join(root,name), fresh=join(src,name), backup=join(dir,'old-'+restore.length);
      mkdirSync(dirname(live),{recursive:true});
      if(existsSync(live)){
        renameSync(live,backup);
        restore.push(()=>renameSync(backup,live));
      }
      renameSync(fresh,live);
      restore.push(()=>renameSync(live,fresh));
    }
    // Git refuses diverged branches and conflicting untracked files, even
    // ignored ones. No reset, stash, clean or forced checkout.
    git(root,'merge','--ff-only','--no-overwrite-ignore',target);
  } catch(error) {
    for(const undo of restore.reverse())undo();
    throw error;
  }
}

async function resolveTag(release){
  if(release.commit)return release;
  const response=await fetch('https://api.github.com/repos/'+repo+'/commits/'+release.tag,{
    headers:{'User-Agent':'Kiku-Studio'},redirect:'error',signal:AbortSignal.timeout(12000),
  });
  if(!response.ok)fail('release');
  return {...release,commit:(await response.json()).sha};
}

async function waitForExit(pid){
  for(let i=0;i<200;i++){
    try {process.kill(pid,0);}
    catch(e){if(e.code==='ESRCH')return;}
    await delay(100);
  }
  fail('busy');
}

async function switchVersion(plan,pid){
  await waitForExit(pid);
  let unlock;
  for(let i=0;i<200;i++){
    try {unlock=acquireLauncherLock(plan.root);break;}
    catch(e){if(e.studioStatus!=='locked')throw e;}
    await delay(150);
  }
  if(!unlock)fail('busy');
  try {
    if(plan.installer){
      const {path,digest}=plan.installer;
      if('sha256:'+createHash('sha256').update(readFileSync(path)).digest('hex')!==digest)fail('release');
      run(plan.root,path,['--dir',plan.root,'--quiet','--update','--no-start'],'install',1200000);
    }else{
      await backupProfile(plan.root);
      activate(plan);
    }
  } finally {unlock();}
}

const send=(event,extras={})=>process.stdout.write(JSON.stringify({event,...extras})+'\n');

async function main([action,current,tag,pid]){
  const release=await latest(current);
  if(action==='check')return send('checked',{tag:release?.tag??''});
  if(action!=='prepare'||!release||release.tag!==tag||!Number.isSafeInteger(+pid)||+pid<=0)fail('release');
  const dir=mkdtempSync(join(project,'control','target','update-'));
  let installing=false,done=false;
  try {
    let plan;
    if(existsSync(join(project,packaged))){
      send('fetch');
      plan={root:project,installer:await downloadInstaller(dir,release)};
    }else plan=stage(project,dir,await resolveTag(release),event=>send(event));
    const input=createInterface({input:process.stdin});
    send('ready');
    for await(const line of input){
      if(line!=='install')return;
      installing=true;
      await switchVersion(plan,+pid);
      const child=spawn(join(project,binary),[],{cwd:project,stdio:'ignore',detached:true});
      await new Promise((ok,bad)=>{child.once('spawn',ok);child.once('error',bad);});
      child.unref();
      done=true;
      return;
    }
  } catch(e) {
    if(!installing)throw e;
    // The Studio window has already closed. Keep backups for recovery.
    spawnSync(system('WindowsPowerShell\\v1.0\\powershell'),['-NoProfile','-Command',
      "Add-Type -AssemblyName System.Windows.Forms; [void][Windows.Forms.MessageBox]::Show('Kiku could not complete the update. Close any remaining Studio or bot sessions, check the project folder and reopen Kiku Studio.','Kiku Studio')"],{windowsHide:true});
    return;
  } finally {
    if(!installing || done){
      rmSync(dir,{recursive:true,force:true,maxRetries:3});
    }
  }
}

if(process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  // If Studio closes during compilation the command pipe reaches EOF.
  // Let the finally block discard the isolated build without installing.
  process.stdout.on('error',()=>{});
  main(process.argv.slice(2)).catch(e=>{send('failed',{code:e.updateCode??'unexpected'});});
}
