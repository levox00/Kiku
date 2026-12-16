import {createHash} from 'node:crypto';
import {ensure,fields} from './store.js';
import {applyPersonality,personalityView,revertPersonality} from './control-api.js';
import {LOCAL_SERVER} from './local-call.js';

// Use the very same rows as /character and /personality. Never copy a
// character between accounts, or let a stale desktop draft pick its scope.
export function studioProfile(store, {brainGuildId,owner}, edit, revert=false) {
  const scope=brainGuildId+':'+owner;
  function read() {
    const view=personalityView(store,scope);
    const p=store.voicePrefs(scope);
    const card=p.character ? store.get(scope,'character',p.character) : null;
    const character=card ? Object.fromEntries(Object.keys(fields.character).map(k=>[k,card[k]??''])) : {};
    const inherited=!Object.hasOwn(view.stable,'traits') && !!p.stable.traits;
    // Mood, friendship and learned behavior can evolve during a conversation.
    // Only include user-editable settings and the active card in the guard.
    const revision=createHash('sha256').update(JSON.stringify([
      scope,card?.id,card?.rev,view.mode,p.stable,inherited,p.mood
    ])).digest('hex');
    return {...view,stable:p.stable,character,inherited,revision,linked:brainGuildId!==LOCAL_SERVER};
  }
  if(edit===undefined)return read();
  return store.tx(()=>{
    const current=read();
    ensure(current.revision===edit?.revision,'Profile changed. Copy your draft, reload the profile and try again.');
    if(revert)revertPersonality(store,edit.id,scope);
    else {
      if(edit.character){
        const changes=edit.character;
        ensure(Object.keys(changes).length && Object.keys(changes).every(k=>Object.hasOwn(fields.character,k)),'Invalid character fields.');
        const id=store.prefs(scope).character;
        if(id)store.update(scope,'character',id,changes,store.get(scope,'character',id).rev);
        else {
          const created=store.create(scope,'character',{name:store.identity().name,language:'en',...changes});
          store.setPrefs(scope,{initialized:true,character:created.id});
        }
      }
      if(!edit.character || Object.keys(edit.stable??{}).length || 'mode' in edit || 'mood' in edit)
        applyPersonality(store,edit,scope);
    }
    return read();
  });
}
