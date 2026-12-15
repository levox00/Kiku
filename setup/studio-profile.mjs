// Installer and checkout updater share a profile format. Never log secrets, file
// inventories or SQL rows. Existing profiles are not merge targets.
import {createHash} from 'node:crypto';
import {constants, copyFileSync, createReadStream, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync,
  readFileSync, realpathSync, renameSync, rmSync, symlinkSync, unlinkSync, writeFileSync} from 'node:fs';
import {dirname, isAbsolute, join, relative, resolve, sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import * as sqlite from 'node:sqlite';
import {acquireLauncherLock} from './studio-session.mjs';

const database='data/companion-studio/studio.sqlite';
const {DatabaseSync,backup}=sqlite;
const profile=['.env','setup/tools.json','data/haru-meta.json','data/companion-studio','data/backups'];
const snapshots='data/studio-snapshots';
const reserved=new Set(['control-token','studio.sqlite-wal','studio.sqlite-shm','studio.sqlite-journal']);
const stat=path=>lstatSync(path,{throwIfNoEntry:false});
const ensure=(ok,message)=>{if(!ok)throw new Error(message);};
const mkdir=path=>mkdirSync(path,{recursive:true,mode:0o700});
const copy=(from,to)=>copyFileSync(from,to,constants.COPYFILE_EXCL);

function folder(path){
  const info=stat(path);
  ensure(!info || info.isDirectory(),'Expected an ordinary profile directory.');
}

function* inventory(root,name){
  const path=join(root,name);
  const info=stat(path);
  if(!info)return;
  ensure(!info.isSymbolicLink(),'Linked profile files are not supported.');
  if(info.isFile()){
    yield name;
    return;
  }
  ensure(info.isDirectory(),'Unexpected profile entry.');
  for(const entry of readdirSync(path).sort()){
    if(name==='data/companion-studio' && reserved.has(entry))continue;
    yield* inventory(root,name+'/'+entry);
  }
}

async function digest(path){
  const hash=createHash('sha256');
  for await(const chunk of createReadStream(path))hash.update(chunk);
  return hash.digest('hex');
}

function checkDatabase(path){
  const db=new DatabaseSync(path,{readOnly:true});
  try {
    ensure(db.prepare('PRAGMA integrity_check').get().integrity_check==='ok','Brain integrity check failed.');
  }finally{db.close();}
}

async function snapshotDatabase(from,to){
  // SQLite online backup includes committed WAL pages, even if the last exit
  // left an uncheckpointed WAL. It never checkpoints the live database.
  ensure(stat(from)?.size>0,'Missing database header.');
  const source=new DatabaseSync(from,{readOnly:true});
  try{
    if(backup)await backup(source,to);
    else source.prepare('VACUUM INTO ?').run(to); // Older Node 22 builds
  }finally{source.close();}
  const db=new DatabaseSync(to);
  try{db.exec('PRAGMA journal_mode=DELETE');}finally{db.close();}
}

function* entries(root){
  folder(join(root,'data'));
  folder(join(root,'setup'));
  for(const name of profile)yield* inventory(root,name);
}

export async function verifyProfile(root){
  folder(root);
  for(const name of reserved)ensure(!stat(join(root,'data/companion-studio',name)),'Unexpected runtime file.');
  const file=join(root,'manifest.json');
  ensure(stat(file)?.isFile(),'Missing snapshot manifest.');
  const manifest=JSON.parse(readFileSync(file,'utf8'));
  const names=[...entries(root)];
  ensure(manifest.schema===1 && names.length>0 &&
    Object.keys(manifest.files).length===names.length,'Invalid snapshot inventory.');
  // File names come from a fresh walk through the allowlist, never from JSON.
  for(const name of names){
    ensure(await digest(join(root,name))===manifest.files[name],'Snapshot digest mismatch.');
  }
  if(names.includes(database))checkDatabase(join(root,database));
  return names;
}

export async function backupProfile(root,destination=root){
  const names=[...entries(root)];
  ensure(names.length>0,'No profile found.');
  folder(join(destination,'data'));
  const base=join(destination,snapshots);
  folder(base);
  mkdir(base);
  const temp=mkdtempSync(join(base,'.pending-'));
  const files={};
  try{
    for(const name of names){
      const from=join(root,name),to=join(temp,name);
      mkdir(dirname(to));
      if(name===database)await snapshotDatabase(from,to);
      else copy(from,to);
      files[name]=await digest(name===database?to:from);
    }
    writeFileSync(join(temp,'manifest.json'),JSON.stringify({schema:1,files},null,2),{flag:'wx',mode:0o600});
    await verifyProfile(temp);
    const out=join(base,new Date().toISOString().replace(/[:.]/g,'-')+'-'+temp.slice(-6));
    renameSync(temp,out);
    return out;
  }finally{
    if(existsSync(temp))rmSync(temp,{recursive:true,force:true});
  }
}

function inside(parent,path){
  const part=relative(parent,path);
  return !isAbsolute(part) && part!=='..' && !part.startsWith('..'+sep);
}

function checkEmpty(root){
  folder(root);
  folder(join(root,'data'));
  folder(join(root,'setup'));
  folder(join(root,'Brain_Cascade_Starter'));
  const env=join(root,'.env');
  if(stat(env)){
    const template=join(root,'.env.example');
    ensure(stat(env).isFile() && stat(template)?.isFile() &&
      readFileSync(env).equals(readFileSync(template)),'Destination already has credentials.');
  }
  for(const name of profile.slice(2)){
    ensure(!stat(join(root,name)),'Destination already has profile data.');
  }
}

// Explicit, same-PC migration only. Do not copy multi-GB weights, or move
// Python environments with absolute paths embedded in their launchers.
function modelLinks(source,root,missingModelsOnly=false){
  const names=['models','Brain_Cascade_Starter/models'];
  if(!missingModelsOnly)names.push('vendor',
    ...readdirSync(source).filter(name=>/^\.venv(?:-[\w-]+)?$/.test(name)));
  return names.filter(name=>stat(join(source,name)) && (!missingModelsOnly || !stat(join(root,name)))).map(name=>{
    const from=realpathSync(join(source,name)),to=join(root,name);
    ensure(stat(from)?.isDirectory() && !inside(from,root) && !inside(root,from) &&
      !stat(to),'Existing or invalid model folder.');
    return {from,to};
  });
}

function addLinks(links,undo){
  for(const {from,to} of links){
    mkdir(dirname(to));
    symlinkSync(from,to,'junction');
    undo.push(()=>unlinkSync(to));
  }
}

// For users who already have a populated Studio profile. Never merge databases,
// replace existing directories, or import old executable/runtime folders here.
export function linkMissingModels(source,root){
  const old=realpathSync(source),next=realpathSync(root);
  ensure(!inside(old,next) && !inside(next,old),'Use separate installations.');
  for(const path of [old,next]){
    folder(join(path,'data'));
    folder(join(path,'Brain_Cascade_Starter'));
    ensure(stat(join(path,database))?.isFile(),'Missing Studio database.');
  }
  const unlock=acquireLauncherLock(next);
  const undo=[];
  try{
    addLinks(modelLinks(old,next,true),undo);
  }catch(error){
    for(const rollback of undo.reverse())rollback();
    throw error;
  }finally{unlock();}
}

export async function restoreProfile(snapshot,root,links=[]){
  const names=await verifyProfile(snapshot);
  checkEmpty(root);
  const undo=[];
  try{
    addLinks(links,undo);
    for(const name of names){
      // Setup has already discovered the new machine's Node and FFmpeg.
      if(name==='setup/tools.json')continue;
      const to=join(root,name);
      mkdir(dirname(to));
      if(name==='.env' && stat(to)){
        const template=join(root,'.env.example');
        ensure(readFileSync(to).equals(readFileSync(template)),'Destination credentials changed.');
        unlinkSync(to);
        undo.push(()=>copy(template,to));
      }
      copy(join(snapshot,name),to);
      undo.push(()=>unlinkSync(to));
    }
    if(names.includes(database))checkDatabase(join(root,database));
    const python=join(root,'.venv/Scripts/python.exe');
    const tools=join(root,'setup/tools.json');
    if(stat(python)?.isFile() && stat(tools)?.isFile()){
      const settings=JSON.parse(readFileSync(tools,'utf8').replace(/^\uFEFF/,''));
      if(!settings.python){
        settings.python=realpathSync(python);
        writeFileSync(tools,JSON.stringify(settings));
      }
    }
  }catch(error){
    for(const rollback of undo.reverse())rollback();
    throw error;
  }
}

export async function migrateProfile(source,root){
  checkEmpty(root);
  const old=realpathSync(source);
  mkdir(root);
  const next=realpathSync(root);
  ensure(!inside(old,next) && !inside(next,old),'Use separate installations.');
  ensure(stat(join(old,database))?.isFile(),'No Kiku database found.');
  folder(join(old,'data'));
  const links=modelLinks(old,next);
  const unlock=acquireLauncherLock(next);
  try{
    const release=acquireLauncherLock(old);
    try{
      const snapshot=await backupProfile(old,next);
      await restoreProfile(snapshot,next,links);
      return snapshot;
    }finally{release();}
  }finally{unlock();}
}

async function main([action,first,second]){
  if(action==='verify' && first)await verifyProfile(resolve(first));
  else if(action==='backup' && first)await backupProfile(resolve(first));
  else if(action==='migrate' && first && second)await migrateProfile(resolve(first),resolve(second));
  else if(action==='link-models' && first && second)linkMissingModels(resolve(first),resolve(second));
  else if(action==='restore' && first && second){
    const root=resolve(second);
    checkEmpty(root);
    const unlock=acquireLauncherLock(root);
    try{await restoreProfile(resolve(first),root);}finally{unlock();}
  }else throw new Error('Invalid command.');
  console.log('Kiku profile check succeeded.');
}

if(process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  main(process.argv.slice(2)).catch(error=>{
    console.error(error.studioStatus==='locked'?'Close Kiku Studio first.':
      'Profile operation stopped. Check source, free space, database integrity and destination. Existing profiles cannot be merged.');
    process.exitCode=1;
  });
}
