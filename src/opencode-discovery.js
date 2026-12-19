import fs from 'node:fs';
import {win32 as path} from 'node:path';

// Never run a shell shim, desktop GUI or executable from the current project.
// Discover the CLI without opening OpenCode, its account store or its config.
const local = value => typeof value === 'string' && /^[a-z]:[\\/]/i.test(value) &&
  !/[\0-\x1f"<>|:*?]/.test(value.slice(2)) && !/(?:^|[\\/])\.\.(?:[\\/]|$)/.test(value);
const within = (dir,file) => {
  const relative=path.relative(dir,file);
  return relative && relative!=='..' && !relative.startsWith('..\\') && !path.isAbsolute(relative);
};

export function discoverOpenCode(env=process.env, io=fs) {
  const home=env.USERPROFILE || env.HOME;
  const localApp=env.LOCALAPPDATA || (local(home) && path.join(home,'AppData','Local'));
  const roaming=env.APPDATA || (local(home) && path.join(home,'AppData','Roaming'));
  const found=[], seen=new Set();

  function probe(label,dir,file) {
    if(!local(dir))return false;
    try {
      const candidate=path.join(dir,file);
      const stat=io.statSync(candidate,{throwIfNoEntry:false});
      if(!stat?.isFile() || !stat.size)return false;
      const exe=io.realpathSync(candidate);
      if(!local(exe) || !within(dir,exe) ||
         path.basename(exe).toLowerCase()!==path.basename(file).toLowerCase())return false;
      const key=exe.toLowerCase();
      if(!seen.has(key)){
        seen.add(key);
        found.push({label,exe});
      }
      return true;
    } catch { return false; }
  }

  const stock='OpenCode';
  if(local(home)){
    probe(stock,path.join(home,'.opencode'),'bin/opencode.exe');
    probe(stock,path.join(home,'.local','bin'),'opencode.exe');
    probe(stock,path.join(home,'scoop','apps','opencode'),'current/opencode.exe');
    probe(stock,path.join(home,'.bun'),'bin/opencode.exe');
  }
  if(local(localApp))probe(stock,path.join(localApp,'Microsoft','WinGet'),'Links/opencode.exe');

  // Both npm commands (opencode and opencode2) can point at @opencode/cli.
  // Legacy opencode-ai ships a native optional dependency instead.
  const programFiles=[env.ProgramFiles || env.PROGRAMFILES,env['ProgramFiles(x86)'] || env['PROGRAMFILES(X86)']].filter(local);
  const npmRoots=[
    ...(local(roaming)?[path.join(roaming,'npm','node_modules')]:[]),
    ...programFiles.map(p=>path.join(p,'nodejs','node_modules')),
    ...(local(home)?[path.join(home,'.bun','install','global','node_modules')]:[]),
  ];
  const arch=env.PROCESSOR_ARCHITECTURE?.toLowerCase()==='arm64'?'arm64':'x64';
  for(const root of npmRoots){
    probe(stock,root,'@opencode/cli/bin/opencode.exe');
    for(const prefix of ['opencode-ai/node_modules/','']){
      const pkg=prefix+'opencode-windows-'+arch;
      if(!probe(stock,root,pkg+'/bin/opencode.exe'))probe(stock,root,pkg+'-baseline/bin/opencode.exe');
    }
  }

  // Desktop distributions bundle a standalone sidecar. Ignore staged updater
  // copies and the GUI (including the ambiguous desktop name OpenCode.exe).
  const roots=local(localApp)?[path.join(localApp,'Programs'),localApp,...programFiles]:programFiles;
  for(const [label,folders] of [
    [stock,['OpenCode']],
    ['OpenCode Dev',['OpenCode Dev','OpenCode-Dev','OpenCode (Dev)']],
    ['OpenCode Rune',['OpenCode Rune','OpenCode-Rune']],
  ]){
    for(const base of roots){
      for(const folder of folders){
        const dir=path.join(base,folder);
        probe(label,dir,'opencode-cli.exe') ||
          probe(label,dir,'resources/bin/opencode.exe') ||
          probe(label,dir,'resources/opencode-cli.exe');
      }
    }
  }
  return found;
}
