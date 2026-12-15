import {test} from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdtempSync,mkdirSync,writeFileSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
import {newer,latest,clean,prepare,activate,downloadInstaller} from '../setup/studio-update.mjs';
const services=['bot/target/release/kiku-bot.exe','Brain_Cascade_Starter/target/release/brain-cascade.exe'];

const release={draft:false,prerelease:false,tag_name:'v0.10.0',target_commitish:'1'.repeat(40),
  html_url:'https://github.com/levox00/Kiku/releases/tag/v0.10.0'};
const response=changes=>async url=>{
  assert.equal(url,'https://api.github.com/repos/levox00/Kiku/releases/latest');
  return Response.json({...release,...changes});
};

test('checks stable Kiku versions numerically, rejects untrusted or non-release metadata',async()=>{
  assert.equal(newer('v1.0.0','v0.99.99'),true);
  assert.equal((await latest('v0.9.9',response())).tag,'v0.10.0');
  assert.equal(await latest('v0.10.0',response()),null);
  assert.equal(await latest('v2.0.1',response()),null);
  for(const tag of ['0.1','main','v01.2.3','v2.0.0-rc.2','v2.3.4/extra'])assert.throws(()=>newer(tag,'v0.1.0'));
  for(const change of [{draft:true},{prerelease:true},{html_url:'https://example.com/'}])
    await assert.rejects(latest('v0.1.0',response(change)),/release/);
  await assert.rejects(latest('v0.1.0',async()=>{throw Error('offline');}),/network/);
});

function fixture(t){
  const root=mkdtempSync(join(tmpdir(),'Kiku updater '));
  t.after(()=>rmSync(root,{recursive:true,force:true,maxRetries:4}));
  const git=(...args)=>execFileSync('git',args,{cwd:root,windowsHide:true,encoding:'utf8'}).trim();
  const write=(path,data)=>writeFileSync(join(root,path),data);
  const read=path=>readFileSync(join(root,path),'utf8');
  git('init','--initial-branch=main');
  git('config','user.name','Kiku tests');
  git('config','user.email','fixture@example.invalid');
  git('config','commit.gpgSign','false');
  git('remote','add','origin','https://github.com/levox00/Kiku.git');
  write('.gitignore','node_modules/\ntarget/\ndata/\n.env\n');
  function commit(version){
    write('package.json',JSON.stringify({version}));
    write('package-lock.json',JSON.stringify({version,packages:{'':{version}}}));
    git('add','--','.gitignore','package.json','package-lock.json');
    git('commit','-m',version);
    return git('rev-parse','HEAD');
  }
  const before=commit('1.0.0');
  git('switch','--quiet','-c','next');
  const target=commit('1.1.0');
  git('switch','--quiet','main');
  const binary='control/target/debug/kiku-studio.exe';
  mkdirSync(join(root,'control/target/debug'),{recursive:true});
  mkdirSync(join(root,'node_modules'));
  write(binary,'old');
  for(const service of services){
    mkdirSync(join(root,service,'..'),{recursive:true});
    write(service,'old');
  }
  write('.env','private fixture');
  write('untracked.txt','keep');
  const compile=src=>{
    mkdirSync(join(src,'control/target/debug'),{recursive:true});
    writeFileSync(join(src,binary),'new');
    for(const service of services){
      mkdirSync(join(src,service,'..'),{recursive:true});
      writeFileSync(join(src,service),'new');
    }
  };
  const make=(builder=compile)=>prepare(root,mkdtempSync(join(root,'control/target/update-')),before,target,
    'v1.1.0',()=>{},builder,()=>assert.fail('version change alone must not replace dependencies'));
  return {root,make,git,write,read,binary,target,before};
}

test('build stays separate until activation, retains local data and uses one executable path',t=>{
  const {root,make,read,binary,target,before}=fixture(t);
  const plan=make();
  assert.equal(clean(root),before);
  assert.equal(read(binary),'old');
  activate(plan);
  assert.equal(clean(root),target);
  assert.equal(read(binary),'new');
  for(const service of services)assert.equal(read(service),'new');
  assert.equal(read('.env'),'private fixture');
  assert.equal(read('untracked.txt'),'keep');
});

test('failed build, wrong remote and edits made after preparation leave Studio untouched',t=>{
  const {make,git,read,write,binary,before,root}=fixture(t);
  assert.throws(()=>make(()=>{throw Error('build');}),/build/);
  assert.equal(clean(root),before);
  const plan=make();
  write('package.json','edited while building');
  assert.throws(()=>activate(plan),/changes/);
  assert.equal(read(binary),'old');
  assert.equal(read('package.json'),'edited while building');
  git('remote','set-url','origin','https://example.com/Kiku.git');
  assert.throws(()=>clean(root),/checkout/);
});

test('a failed fast-forward restores the original executable',t=>{
  const {make,read,binary,root,before}=fixture(t);
  assert.throws(()=>activate({...make(),target:'0'.repeat(40)}),/git/);
  assert.equal(read(binary),'old');
  for(const service of services)assert.equal(read(service),'old');
  assert.equal(clean(root),before);
});

test('installed Studio verifies the exact installer asset and its digest before writing',async t=>{
  const dir=mkdtempSync(join(tmpdir(),'kiku-setup-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true}));
  const tag='v0.52.0',name='Kiku-Studio-Setup-'+tag+'.exe';
  const bytes=Buffer.from('MZmock');
  const installer={name,size:bytes.length,digest:'sha256:'+createHash('sha256').update(bytes).digest('hex'),
    browser_download_url:'https://github.com/levox00/Kiku/releases/download/'+tag+'/'+name};
  const get=async url=>{assert.equal(url,installer.browser_download_url);return new Response(bytes);};
  for(const change of [{size:5},{size:7},{digest:'sha256:'+'0'.repeat(64)},{browser_download_url:'https://example.com'},{name:'source.zip'}]){
    await assert.rejects(downloadInstaller(dir,{tag,installer:{...installer,...change}},get),/release/);
  }
  await assert.rejects(downloadInstaller(dir,{tag},get),/release/);
  const {path}=await downloadInstaller(dir,{tag,installer},get);
  assert.deepEqual(readFileSync(path),bytes);
});
