import {DatabaseSync} from 'node:sqlite';
// Read-only gate: starting the service must not initialize/migrate a user DB.
export function brainSchemaReady(dbPath){
  let db;
  try{
    db=new DatabaseSync(dbPath,{readOnly:true});
    const found=new Set(db.prepare("SELECT name FROM sqlite_master WHERE type='table'").all().map(row=>row.name));
    return ['brain_import','scopes','people','transcripts','checkpoints','memories','events'].every(x=>found.has(x));
  }catch{return false;}finally{db?.close();}
}
