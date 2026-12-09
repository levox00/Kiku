// Components V2 renderer. One accent-coloured container holds the page title,
// description, labelled fields and action rows. Discord counts all Text Display
// characters together (4000 max), so the renderer budgets before sending.
export const EPHEMERAL=64;
export const IS_COMPONENTS_V2=32768;
export const ACCENT=0x7878ba;
const MAX_TEXT=3900, MAX_COMPONENTS=40, MAX_FIELDS=12, MAX_ROWS=8;
const clip=(v,n)=>String(v??'').slice(0,n);
const text=(content)=>({type:10,content});
const separator=()=>({type:14,divider:true,spacing:1});
export function render(view={},controls=[],files=[],{note=''}={}){
  const title=view?.title?clip(view.title,250):'';
  const description=clip(view?.description??'',3500);
  const fields=(Array.isArray(view?.fields)?view.fields:[]).slice(0,MAX_FIELDS).map(f=>({name:clip(f.name,200),value:clip(f.value??'-',900)}));
  // Controls may mix labelled sections (plain strings) with action rows. Both
  // are laid out after the text, and the whole tree shares Discord's 40
  // component limit, so the count below includes every nested button.
  const blocks=[];
  for(const item of (Array.isArray(controls)?controls:[])){
    if(typeof item==='string'){const s=clip(item,200);if(s)blocks.push(text(s));continue;}
    if(!item||!Array.isArray(item.components)||!item.components.length)continue;
    // Discord action rows only accept interactive components (2,3,5,6,7,8):
    // text displays and other layout children move out of the row. A select
    // menu spans the whole row width, so it always gets a row of its own.
    for(const c of item.components)if(c?.type===10)blocks.push(c);
    const rest=item.components.filter(c=>c?.type!==10);
    for(const sel of rest.filter(c=>c.type===3))blocks.push({type:1,components:[sel]});
    const others=rest.filter(c=>c.type!==3);
    for(let k=0;k<others.length;k+=5)blocks.push({type:1,components:others.slice(k,k+5)});
  }  for(const f of (Array.isArray(files)?files:[]).slice(0,4))blocks.push({type:13,file:{url:'attachment://'+clip(f.name||'file',100)}});
  const size=c=>c.type===1?1+c.components.length:1;
  const reserve=blocks.length?1+blocks.reduce((n,c)=>n+size(c),0):0;
  const children=[];let textLeft=MAX_TEXT,headLeft=MAX_COMPONENTS-1-reserve;
  const push=(content)=>{if(headLeft<=0||textLeft<=0)return false;const s=clip(content,Math.min(4000,textLeft));if(!s)return false;children.push(text(s));textLeft-=s.length;headLeft--;return true;};
  if(note)push(clip(note,1800));
  if(title){push('# '+title);if(headLeft>0){children.push(separator());headLeft--;}}
  if(description)push(description);
  let usedFields=0;
  for(const f of fields){
    if(!push('\u200B**'+f.name+'**\n'+f.value))break;
    usedFields++;
    if(usedFields<fields.length&&headLeft>0){children.push(separator());headLeft--;}
  }
  if(blocks.length)children.push(separator());
  for(const b of blocks){
    if(1+children.length+size(b)>MAX_COMPONENTS)break;
    children.push(b);
  }
  return {components:[{type:17,accent_color:ACCENT,components:children}],...(blocks.some(b=>b.type===13)?{files:(Array.isArray(files)?files:[]).slice(0,4)}:{}),allowedMentions:{parse:[]}};
}export function renderNote(content){return render({description:content});}
