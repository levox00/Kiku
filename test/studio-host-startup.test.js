import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

// Execute the real entry point, including model job registration. Parsing the
// module without evaluating it misses undefined startup bindings. Stop at
// login, before any gateway traffic, and never bind Studio's working port.
test('bundled host builds its model registry and reaches Discord login with a fresh profile', t => {
  const dir = mkdtempSync(join(tmpdir(),'kiku-host-test-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true,maxRetries:4}));
  const host = new URL('../setup/studio-host.mjs',import.meta.url);
  const source = `
    import {Client} from 'discord.js';
    import {Server} from 'node:http';
    process.chdir(process.env.HARU_DATA_DIR);
    const listen = Server.prototype.listen;
    Server.prototype.listen = function(port, address, cb) {
      return listen.call(this, 0, '127.0.0.1', cb);
    };
    Client.prototype.login = async function(token) {
      if (token !== 'offline-fixture') process.exit(2);
      console.log('Offline login reached');
      process.exit(0);
    };
    await import(${JSON.stringify(host.href)});
  `;
  const {status,stdout,stderr,error} = spawnSync(process.execPath,['--input-type=module','-e',source],{
    cwd:fileURLToPath(new URL('../',import.meta.url)), timeout:20000, encoding:'utf8', windowsHide:true,
    env:{PATH:process.env.PATH, SystemRoot:process.env.SystemRoot, TEMP:dir, TMP:dir, HOME:dir,
      HARU_DATA_DIR:dir, DISCORD_TOKEN:'offline-fixture', DISCORD_GUILD_ID:'123456789012345678'},
  });
  assert.ifError(error);
  assert.equal(status,0,stderr);
  assert.match(stdout,/Offline login reached/);
});
