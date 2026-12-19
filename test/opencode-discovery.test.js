import {test} from 'node:test';
import assert from 'node:assert/strict';
import {win32 as path} from 'node:path';
import {discoverOpenCode} from '../src/opencode-discovery.js';

const env={
  USERPROFILE:'C:\\Users\\Kiku',
  LOCALAPPDATA:'D:\\User Data\\Local',
  APPDATA:'D:\\User Data\\Roaming',
  ProgramFiles:'C:\\Program Files',
};
const npm=path.join(env.APPDATA,'npm','node_modules');
const programs=path.join(env.LOCALAPPDATA,'Programs');
const cli=path.join(npm,'@opencode','cli','bin','opencode.exe');
const rune=path.join(programs,'OpenCode Rune','opencode-cli.exe');
const dev=path.join(env.ProgramFiles,'OpenCode Dev','opencode-cli.exe');

function filesystem(...files){
  const entries=new Map(files.map(file=>{
    const [alias,real]=Array.isArray(file)?file:[file,file];
    return [alias.toLowerCase(),real];
  }));
  return {
    statSync(file){
      const real=entries.get(file.toLowerCase());
      if(real instanceof Error)throw real;
      if(real!==undefined)return {isFile:()=>real!==null,size:real?123:0};
    },
    realpathSync(file){return entries.get(file.toLowerCase());},
  };
}

test('OpenCode finds installed npm, Dev and Rune CLIs in stable order',()=>{
  const gui=path.join(programs,'OpenCode','OpenCode.exe');
  const staged=path.join(env.APPDATA,'rune-opencode','cli','0.0.0-dev','opencode-cli.exe');
  const shim=path.join(env.APPDATA,'npm','opencode.cmd');
  const io=filesystem(gui,staged,shim,dev,rune,cli);
  assert.deepEqual(discoverOpenCode(env,io),[
    {label:'OpenCode',exe:cli},
    {label:'OpenCode Dev',exe:dev},
    {label:'OpenCode Rune',exe:rune},
  ]);
});

test('OpenCode recognizes legacy native npm packages and the baseline fallback',()=>{
  const pkg=path.join(npm,'opencode-ai','node_modules');
  const x64=path.join(pkg,'opencode-windows-x64','bin','opencode.exe');
  const baseline=path.join(pkg,'opencode-windows-x64-baseline','bin','opencode.exe');
  const arm=path.join(npm,'opencode-windows-arm64','bin','opencode.exe');
  assert.deepEqual(discoverOpenCode(env,filesystem(arm,x64,baseline)),[{label:'OpenCode',exe:x64}]);
  assert.deepEqual(discoverOpenCode(env,filesystem(baseline)),[{label:'OpenCode',exe:baseline}]);
  assert.deepEqual(discoverOpenCode({...env,PROCESSOR_ARCHITECTURE:'ARM64'},filesystem(x64,arm)),[
    {label:'OpenCode',exe:arm},
  ]);
});

test('OpenCode resolves aliases once and accepts known desktop sidecars',()=>{
  const alias=path.join(npm,'opencode-windows-x64','bin','opencode.exe');
  const stock=path.join(programs,'OpenCode','resources','bin','opencode.exe');
  const io=filesystem(cli,[alias,cli.toUpperCase()],stock);
  assert.deepEqual(discoverOpenCode(env,io),[
    {label:'OpenCode',exe:cli},
    {label:'OpenCode',exe:stock},
  ]);
});

test('OpenCode skips inaccessible, invalid or redirected entries and untrusted PATH',()=>{
  const desktop=path.join(programs,'OpenCode','opencode-cli.exe');
  const fake='C:\\Temp\\opencode.exe';
  const io=filesystem([desktop,null],[dev,new Error('EACCES')],[cli,fake],fake,rune);
  assert.deepEqual(discoverOpenCode({...env,PATH:'C:\\Temp'},io),[{label:'OpenCode Rune',exe:rune}]);
  const invalid={
    USERPROFILE:'relative',APPDATA:'\\\\server\\share',LOCALAPPDATA:'C:\\Temp\\..\\Shared',
    ProgramFiles:'C:relative',PATH:'C:\\Temp',
  };
  const probes=[];
  assert.deepEqual(discoverOpenCode(invalid,{statSync:file=>probes.push(file)}),[]);
  assert.deepEqual(probes,[]);
});

test('OpenCode falls back to default user AppData when launcher variables are absent',()=>{
  const exe=path.join(env.USERPROFILE,'AppData','Local','Programs','OpenCode Rune','opencode-cli.exe');
  assert.deepEqual(discoverOpenCode({USERPROFILE:env.USERPROFILE},filesystem(exe)),[
    {label:'OpenCode Rune',exe},
  ]);
  assert.deepEqual(discoverOpenCode({},filesystem(cli,rune)),[]);
});
