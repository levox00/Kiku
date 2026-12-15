import test from 'node:test';
import assert from 'node:assert/strict';
import {Cascade} from '../src/cascade.js';

const endpoint='http://127.0.0.1:23456/v1/chat/completions';
const speaker={id:'21',name:'Alex'};
const guest={id:'22',name:'Alex'};

async function request(t,{url=endpoint,model='kiku-convo',api=null,denied=false,group=true}={}){
  const people=group?[speaker,guest]:[speaker];
  const text='Was ist mein Lieblingsspiel?';
  let requestBody;
  const cascade=new Cascade({dialog:{url,model,apiRoute:()=>api},
    audience:()=>people,scopeFor:id=>'11:'+id,
    brain:{retrieve:async({scope,users})=>{
      assert.equal(scope,'11:21');
      assert.deepEqual(users,people.map(p=>p.id));
      if(denied)throw Object.assign(new Error('audience not authorized'),{status:403});
      return {memories:[
        {subject:'22',predicate:'Lieblingsspiel',value:'Schach'},
        {subject:'21',predicate:'Lieblingsspiel',value:'Portal'},
        {subject:'21',status:'historical',predicate:'Lieblingsspiel',value:'Uno'},
        {predicate:'Lieblingsspiel',value:'Go'},
      ]};
    }},
    fetchImpl:async(_,init)=>{requestBody=JSON.parse(init.body);return Response.json({choices:[]});},
    log:()=>{},
  });
  t.after(()=>cascade.close());
  cascade.beginSession({sessionId:'discord:fixture',guildId:'11',ownerId:speaker.id,group,participants:people});
  const turn={controller:new AbortController()};
  const {messages}=await cascade.dialogInput(turn,{userId:speaker.id,name:speaker.name,text});
  await cascade.requestDialog(messages,{signal:turn.controller.signal});
  return requestBody;
}

test('Convo binds typed facts to the current Discord speaker, even with duplicate names',async t=>{
  const body=await request(t);
  assert.deepEqual(body.kiku,{text:'Was ist mein Lieblingsspiel?',facts:['Lieblingsspiel: Portal'],previous:''});
  assert.deepEqual(body.messages,[{role:'user',content:body.kiku.text}]);
});

test('Convo receives no facts after an audience denial',async t=>{
  assert.deepEqual((await request(t,{denied:true})).kiku.facts,[]);
});

test('typed Convo input is absent on normal local and hosted routes',async t=>{
  for(const options of [{model:'local'},{url:'https://example.invalid/v1/chat/completions'},
    {api:{url:endpoint,model:'other'}}]){
    const body=await request(t,options);
    assert.ok(!('kiku' in body));
    assert.equal(body.messages[0].role,'system');
  }
});
