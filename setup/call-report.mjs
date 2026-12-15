// A portable, offline viewer. Only projected synthetic results are embedded.
// All model text is rendered with textContent, never parsed as markup.
function showReport(){
  const data=JSON.parse(document.getElementById('payload').textContent);
  const el=id=>document.getElementById(id);
  const local=!data.route;
  const number=n=>n.toLocaleString('en-US');
  const ms=v=>v==null?'—':number(v)+' ms';
  const time=t=>Math.floor(t/60000)+':'+String(Math.floor(t/1000)%60).padStart(2,'0');
  const median=values=>{
    const a=values.filter(Number.isFinite).sort((a,b)=>a-b);
    return a.length ? Math.round((a[Math.floor((a.length-1)/2)]+a[Math.floor(a.length/2)])/2) : null;
  };
  function add(parent,tag,text='',cls=''){
    const node=document.createElement(tag);
    node.textContent=text;
    node.className=cls;
    parent.append(node);
    return node;
  }
  const tone=x=>local?(x.ok?x.kind:'error'):(x.failed||!x.output?'error':x.keywordMatch?'normal':'review');
  const legend={normal:local?'Replied':'Keyword match',side:'Listened',interrupt:'Interrupted',
    outage:'Injected outage',error:'Unexpected result',review:'Review'};
  const rows=data.rows;
  el('mode').textContent=local?'Offline replay':'DeepSeek Free via 9Router';
  el('intro').textContent=local?'Simulated speakers and scripted replies. Injected outages are expected.':
    'Three people share the name Alex. These answers came from the provider. Keyword matches need human review.';
  el('note').textContent=local?
    'The replay starts at the transcript boundary. Brain writes and playback use test doubles. Time is elapsed scenario time.':
    'Each question starts with the same four synthetic statements. First text measures the first visible stream chunk. Voice handoff ends before synthesis.';
  if(!local){
    const fixture=add(el('setup'),'details');
    add(fixture,'summary','What each Alex said');
    for(const [who,text] of data.context) add(fixture,'p','Alex '+(who+1)+' · '+text);
  }
  const s=data.stats;
  const metrics=local?
    [[number(s.calls),'Calls'],[number(rows.length),'Turns'],[number(s.interruptions),'Interruptions'],[number(s.failures),'Unexpected turns']]:
    [[number(rows.length),'Questions'],[ms(median(rows.map(r=>r.firstTextMs))),'Median first text'],
      [ms(median(rows.map(r=>r.firstTtsMs))),'Median voice handoff'],[number(rows.filter(x=>tone(x)==='review'||tone(x)==='error').length),'Flagged']];
  for(const [v,k] of metrics){
    const card=add(el('metrics'),'div');
    add(card,'span',k);add(card,'strong',v);
  }
  const options=(id,list,render)=>{
    for(const key of new Set(list))add(el(id),'option',render(key)).value=key;
  };
  options('speaker',rows.map(r=>r.speaker).sort((a,b)=>a-b),key=>(data.names[key-1]??'Speaker')+' · '+key);
  options('type',rows.map(tone),key=>legend[key]);
  if(local)options('call',rows.map(r=>r.call),key=>'Call '+key);
  else el('call').parentElement.hidden=true;
  const selects=['speaker','type','call'].map(el);
  let page=0;
  const limit=25;
  function show(){
    const table=el('rows');
    table.replaceChildren();
    const [speaker,type,call]=selects.map(x=>x.value);
    const matches=rows.filter(r=>(!speaker||String(r.speaker)===speaker)&&(!type||tone(r)===type)&&(!call||String(r.call)===call));
    const start=page*limit;
    el('total').textContent=matches.length?(start+1)+'–'+Math.min(start+limit,matches.length)+' of '+number(matches.length):'No matching turns';
    el('previous').disabled=page===0;
    el('next').disabled=start+limit>=matches.length;
    if(!matches.length)add(table,'p','Change a filter or select Reset to see more turns.','empty');
    for(const r of matches.slice(start,start+limit)){
      const item=add(table,'article');
      const side=add(item,'div','','who');
      add(side,'b',data.names[r.speaker-1]+' · '+r.speaker);
      add(side,'small',local?'Call '+r.call+' / '+time(r.atMs):'Question '+r.index);
      const body=add(item,'div','','dialogue');
      add(body,'p',r.text);
      if(r.output){
        const reply=add(body,'div','','reply');
        add(reply,'b','Kiku');add(reply,'span',r.output);
      }
      const state=add(item,'div','','state');
      add(state,'span',legend[tone(r)],'tag '+tone(r));
      if(!local){
        add(state,'small','Text '+ms(r.firstTextMs));
        add(state,'small','Voice '+ms(r.firstTtsMs));
      }
    }
  }
  for(const select of selects)select.onchange=()=>{page=0;show()};
  el('reset').onclick=()=>{for(const select of selects)select.value='';page=0;show()};
  el('previous').onclick=()=>{page--;show()};
  el('next').onclick=()=>{page++;show()};
  show();
}

export function callReport(result,names,context){
  const payload=JSON.stringify({
    names,context,route:result.route,stats:result.stats,
    rows:result.rows.map(({call,speaker,atMs,text,kind,output,firstTextMs,firstTtsMs,keywordMatch,failed,ok},i)=>
      ({index:i+1,call,speaker,atMs,text,kind,output,firstTextMs,firstTtsMs,keywordMatch,failed,ok})),
  }).replaceAll('<','\\u003c');
  return ['<!doctype html><html lang="en"><head><meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width, initial-scale=1">',
    '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; script-src \'unsafe-inline\'; style-src \'unsafe-inline\'">',
    '<title>Kiku · Call replay</title><style>',styles,'</style></head><body><main>',
    '<header><span class="logo">K</span><strong>Kiku</strong><span>Simulation Lab</span><span id="mode"></span></header>',
    '<h1>Call replay</h1><p id="intro"></p><div id="metrics"></div><div id="setup"></div>',
    '<section aria-label="Filter results"><label>Session<select id="call"><option value="">All calls</option></select></label>',
    '<label>Speaker<select id="speaker"><option value="">All speakers</option></select></label>',
    '<label>Outcome<select id="type"><option value="">All outcomes</option></select></label><button id="reset">Reset</button></section>',
    '<nav aria-label="Pages"><b id="total" aria-live="polite"></b><button id="previous">Previous</button><button id="next">Next</button></nav>',
    '<div id="rows"></div><footer id="note"></footer></main>',
    '<script type="application/json" id="payload">',payload,'</script><script>(',showReport.toString(),')()</script></body></html>'].join('');
}

const styles=[
  '*{box-sizing:border-box}body{background:#10141c;color:#f0f3f9;margin:0;font:15px/1.5 system-ui,sans-serif}',
  'main{width:min(1080px,94%);margin:0 auto 50px}header,section,nav,.reply{display:flex;align-items:center;gap:12px}',
  'header{padding:22px 0;border-bottom:1px solid #303a4d;color:#b1bbcd}header strong{font-size:20px;color:white}',
  '.logo{background:#a6e4d8;color:#14282d;font-size:19px;font-weight:800;border-radius:10px;width:33px;text-align:center;padding:2px}',
  '#mode{margin-left:auto;color:#a6e4d8;font-weight:600}h1{font-size:34px;letter-spacing:-.03em;margin:22px 0 0}',
  'p{margin:0}#intro,footer,small,label,nav{color:#b4bfd1}footer{margin-top:22px;font-size:14px}',
  '#metrics{display:grid;grid-template-columns:repeat(4,1fr);gap:10px;margin:22px 0}',
  '#metrics div,details{padding:14px 20px;background:#1b2230;border-radius:12px;border:1px solid #313d52}',
  '#metrics span{font-size:13px;color:#bbcadc}#metrics strong{display:block;font-size:26px;font-variant-numeric:tabular-nums}',
  'section{align-items:flex-end;flex-wrap:wrap}details{margin-bottom:18px}summary{cursor:pointer;color:#a6e4d8}details p{margin:8px 0}',
  'label{font-size:13px;flex:1;min-width:138px}select,button{background:#202a3a;color:#f4f6fb;border:1px solid #455571;border-radius:8px;cursor:pointer;font:500 14px system-ui;height:38px;padding:0 12px}',
  'select{display:block;width:100%;margin-top:5px}button:hover:enabled,select:hover{border-color:#a6e4d8}button:disabled{opacity:.55;cursor:default}',
  ':focus-visible{outline:2px solid #a6e4d8;outline-offset:3px}nav{margin:20px 0 12px;gap:8px}nav b{margin-right:auto;font-size:14px}',
  '#rows{border:1px solid #313d52;border-radius:12px;background:#171e2a}article{display:grid;grid-template-columns:145px 1fr 170px;gap:18px;padding:18px 22px;align-items:start}',
  'article+article{border-top:1px solid #313d52}small{display:block;margin-top:3px;font-size:13px}article b{font-weight:600}',
  '.dialogue{overflow-wrap:anywhere}.reply{align-items:baseline;color:#c5d0e0;margin-top:6px;gap:8px}.reply b{color:#a6e4d8;font-size:13px}',
  '.state{text-align:right}.tag{display:inline-block;font-size:12px;font-weight:600;padding:4px 10px;border-radius:18px;background:#29334a;color:#c3d8ff}',
  '.normal{background:#183c3b;color:#9be0ca}.error,.review{color:#ffbcae;background:#512f36}.outage,.interrupt{color:#fadaaa;background:#453424}.empty{padding:20px}',
  '@media(max-width:720px){header{flex-wrap:wrap;gap:8px}#metrics{grid-template-columns:1fr 1fr}#metrics div{padding:10px}#metrics strong{font-size:20px}article{grid-template-columns:1fr 1fr;padding:14px;gap:10px}.dialogue{grid-row:2;grid-column:1/-1}.state{grid-area:1/2}nav button{padding:0 7px}}',
].join('');
