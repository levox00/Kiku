import {test}from'node:test';import assert from'node:assert/strict';import{createBrainRetrieval,prepareBrainRetrieval}from'../src/brain-retrieval.js';
test('semantic retrieval forwards the audience and ranks only active authorized memory nodes',async()=>{let snapshotArgs,passages;const client={snapshot:async a=>{snapshotArgs=a;return {nodes:[{kind:'memory',status:'active',label:'coffee'},{kind:'memory',status:'review',label:'private review'},{kind:'memory',status:'active',label:'tea'}]}},retrieve:async()=>{throw Error('unexpected fallback')}};const embedding={enabled:true,readyForSearch:true,select:async(q,p,limit)=>{passages=p;assert.equal(limit,1);return [{index:1,score:.9}]}};const args={scope:'10:20',users:['20','30'],query:'tea',limit:1};const result=await createBrainRetrieval(client,embedding)(args);assert.deepEqual(snapshotArgs,{scope:'10:20',users:['20','30']});assert.deepEqual(passages,['coffee','tea']);assert.equal(result.memories[0].value,'tea');});
test('semantic errors and missing audience use scoped keyword search',async()=>{let calls=0;const args={scope:'a',users:['1'],query:'x',limit:2};const client={snapshot:async()=>{throw Error('offline')},retrieve:async a=>{calls++;assert.equal(a,args);return {memories:[]}}};const result=await createBrainRetrieval(client,{enabled:true,readyForSearch:true,select:async()=>[]})(args);assert.deepEqual(result,{memories:[]});assert.equal(calls,1);});

test('prewarming respects a changing solo audience and does not replace a fresh lookup',async()=>{
  let current=true, reads=0;
  const cached=[];
  const args={scope:'10:20',users:['20']};
  const client={snapshot:async request=>{
    assert.deepEqual(request,args);
    return {nodes:[
      {kind:'memory',status:'review',label:'not approved'},
      {kind:'memory',status:'active',label:++reads===1?'old preference':'new preference'},
    ]};
  }};
  const embedding={enabled:true,readyForSearch:true,prime:async nodes=>{cached.push(...nodes);return nodes.length;},select:async(_,nodes,limit)=>{
    assert.deepEqual(nodes,['new preference']);
    assert.equal(limit,1);
    return [{index:0,score:0.9}];
  }};
  assert.equal(await prepareBrainRetrieval(client,embedding,{...args,users:['20','30']}),0);
  assert.equal(await prepareBrainRetrieval(client,embedding,{...args,isCurrent:()=>current}),1);
  assert.deepEqual(await createBrainRetrieval(client,embedding)({...args,query:'preference',limit:1}),{memories:[{value:'new preference',score:0.9}]});
  const pending=prepareBrainRetrieval(client,embedding,{...args,isCurrent:()=>current});
  current=false;
  assert.equal(await pending,0);
  assert.deepEqual(cached,['old preference']);
});

test('cold embeddings immediately use scoped keyword search and warm in the background', async () => {
  const started=Promise.withResolvers();
  let requests=0;
  const args={scope:'10:20',users:['20'],query:'bicycle',limit:6};
  const client={
    snapshot:async()=>{throw new Error('cold retrieval should go straight to keyword search');},
    retrieve:async request=>{assert.equal(request,args);return {memories:[{value:'Violet bicycle'}]};},
  };
  const embedding={enabled:true,readyForSearch:false,warm:()=>{requests++;return started.promise;}};
  try {
    assert.deepEqual(await createBrainRetrieval(client,embedding)(args),{memories:[{value:'Violet bicycle'}]});
    assert.equal(requests,1);
  } finally { started.resolve(); }
});

test('invalid semantic selection falls back to the same scoped request', async () => {
  const args = {scope:'10:20', users:['20','30'], query:'tea', limit:2};
  const fallback = {memories:[{value:'tea'}]};
  const client = {
    snapshot: async () => ({nodes:[
      {kind:'memory',status:'active',label:'coffee'},
      {kind:'memory',status:'active',label:'tea'},
      {kind:'memory',status:'review',label:'unapproved note'},
    ]}),
    retrieve: async request => {
      assert.deepEqual(request,args);
      return fallback;
    },
  };
  const embedding = {
    enabled:true,readyForSearch:true,
    select: async (query, passages) => {
      assert.equal(query,args.query);
      assert.deepEqual(passages,['coffee','tea']);
      return [{index:2,score:1},{index:1,score:0.9}];
    },
  };
  assert.deepEqual(await createBrainRetrieval(client,embedding)(args),fallback);
});

test('a saved time requires a single audience, complete active notes and ranked support', async () => {
  const support = 'Meine Werkstatt am 12. April öffnet um 8:30 Uhr.';
  const alternate = 'Meine Werkstatt am 13. April öffnet um neun Uhr.';
  const conflict = 'Meine Werkstatt am 12. April öffnet später als geplant.';
  const node = (label,status='active') => ({kind:'memory',status,label});
  const args = {scope:'10:20',users:['20'],query:'Wann öffnet meine Werkstatt am 12. April?',limit:1};
  let page = {has_more:false,nodes:[node(support),node(alternate),node(conflict,'review')]};
  let index = 0;
  const client = {snapshot:async ({scope,users})=>{
    assert.equal(scope,args.scope);
    assert.ok(users.includes(args.users[0]));
    return page;
  }};
  const embedding = {enabled:true,readyForSearch:true,select:async()=>[{index,score:.9}]};
  const retrieve = createBrainRetrieval(client,embedding);
  const enabled = {savedClock:true};
  assert.equal((await retrieve(args,enabled)).directReply,'Um 8 Uhr 30.');
  assert.equal((await retrieve(args)).directReply,undefined);
  assert.equal((await retrieve({...args,users:['20','30']},enabled)).directReply,undefined);
  index = 1;
  assert.equal((await retrieve(args,enabled)).directReply,undefined);
  index = 0;
  assert.equal((await retrieve({...args,query:'Wann öffnet meine Werkstatt am 12. April? Und was kostet die Reparatur?'},enabled)).directReply,undefined);
  page = {...page,has_more:true};
  assert.equal((await retrieve(args,enabled)).directReply,undefined);
  page = {has_more:false,nodes:[node(support),node(conflict)]};
  assert.equal((await retrieve(args,enabled)).directReply,undefined);
  page = {has_more:false,nodes:[node(support),...Array.from({length:50},(_,i)=>node(`Notiz ${i}`))]};
  assert.equal((await retrieve(args,enabled)).directReply,undefined);
  page = {has_more:false,nodes:[node(support),node('Meine Werkstatt am 12. April 2027 öffnet um 10 Uhr.')]};
  assert.equal((await retrieve(args,enabled)).directReply,undefined);
  assert.equal((await retrieve({...args,query:'Meine Bestätigungsnummer lautet 7453. Ist das richtig?'},enabled)).directReply,undefined);
});

test('equivalent start verbs use an exact event and date and reject conflicting times', async () => {
  const starts = 'Mein Segelkurs am 20. Juli 2027 beginnt um 9:45 Uhr.';
  const startsLater = 'Mein Segelkurs am 20. Juli 2027 startet um elf Uhr.';
  let notes = [starts, 'Mein Segelkurs am 21. Juli 2027 startet um zehn Uhr.'];
  const retrieve = createBrainRetrieval({
    snapshot: async () => ({has_more:false, nodes:notes.map(label => ({kind:'memory',status:'active',label}))}),
  }, {enabled:true,readyForSearch:true,select:async () => [{index:0,score:.9}]});
  const args = {scope:'10:20',users:['20'],query:'Wann startet mein Segelkurs am 20. Juli 2027?',limit:1};
  const options = {savedClock:true};

  assert.equal((await retrieve(args, options)).directReply,'Um 9 Uhr 45.');
  assert.equal((await retrieve({...args,query:'Wann endet mein Segelkurs am 20. Juli 2027?'}, options)).directReply,undefined);
  assert.equal((await retrieve({...args,query:'Wann startet mein Segelkurs am 20. Juli 2028?'}, options)).directReply,undefined);
  notes = [startsLater];
  assert.equal((await retrieve({...args,query:'Wann beginnt mein Segelkurs am 20. Juli 2027?'}, options)).directReply,'Um 11 Uhr.');
  notes.push(starts);
  assert.equal((await retrieve(args, options)).directReply,undefined);
});

test('two confirmed questions need independently supported answers in the same ranked snapshot', async () => {
  const bike = 'Mein Fahrrad ist violett.';
  const dog = 'Mein Hund heißt Milo.';
  const clock = 'Meine Werkstatt am 12. April öffnet um 8:30 Uhr.';
  let notes = [bike,dog,clock];
  let ranked = [0,1,2];
  let snapshots = 0;
  let rankingCalls = 0;
  let hasMore = false;
  const retrieve = createBrainRetrieval({
    snapshot: async () => {
      snapshots++;
      return {has_more:hasMore,nodes:notes.map(label => ({kind:'memory',status:'active',label}))};
    },
  }, {enabled:true,readyForSearch:true,select:async () => {
    rankingCalls++;
    return ranked.map(index => ({index,score:.9}));
  }});
  const args = {scope:'10:20',users:['20'],query:'Welche Farbe hat mein Fahrrad? Und wie heißt mein Hund?',limit:3};
  const verified = {savedFacts:true,savedClock:true};

  assert.equal((await retrieve(args,verified)).directReply,'Violett.\nMilo.');
  assert.equal(snapshots,1);
  assert.equal(rankingCalls,1);
  assert.equal((await retrieve({...args,query:'Wann öffnet mein Werkstatt am 12. April? Wie heißt mein Hund?'},verified)).directReply,
    'Um 8 Uhr 30.\nMilo.');
  assert.equal((await retrieve({...args,query:'Wann öffnet ihre Werkstatt am 12. April? Wie heißt mein Hund?'},verified)).directReply,
    undefined);
  assert.equal((await retrieve({...args,query:args.query+' Und was kostet die Reparatur?'},verified)).directReply,undefined);
  assert.equal((await retrieve({...args,users:['20','30']},verified)).directReply,undefined);
  assert.equal((await retrieve({...args,query:'Wann öffnet meine Werkstatt am 12. April? Wie heißt mein Hund?'},{savedClock:true})).directReply,
    undefined);
  ranked = [0,2];
  assert.equal((await retrieve({...args,limit:2},verified)).directReply,undefined);
  ranked = [0,1,2];
  hasMore = true;
  assert.equal((await retrieve(args,verified)).directReply,undefined);
  hasMore = false;
  notes = [bike,dog,clock,'Mein Hund heißt Bruno.'];
  assert.equal((await retrieve(args,verified)).directReply,undefined);
});

test('a cancelled snapshot never queues semantic ranking or starts a keyword fallback', async () => {
  const controller = new AbortController();
  const snapshot = Promise.withResolvers();
  const client = {
    snapshot({signal}) { assert.equal(signal,controller.signal);return snapshot.promise; },
    retrieve() { assert.fail('Unexpected keyword lookup after cancellation'); },
  };
  const embedding = {enabled:true,readyForSearch:true,select(){assert.fail('Unexpected E5 request after cancellation');}};
  const configured = createBrainRetrieval(client,embedding);
  const pending = configured({scope:'10:20',users:['20'],query:'tea',limit:1},{signal:controller.signal});
  const cancelled = assert.rejects(pending,{name:'AbortError'});
  controller.abort();
  snapshot.resolve({nodes:[{kind:'memory',status:'active',label:'Tea'}]});
  await cancelled;
});

test('direct color and name replies require a ranked exact note and current conversation context', async () => {
  const bicycle='Welche Farbe hat mein Fahrrad?';
  const cat='Wie heißt meine Katze?';
  const facts=['Mein Fahrrad ist violett.','Meine Katze heißt Nala.','Mein Auto ist rot.'];
  let notes=facts;
  let selected=0;
  const retrieve=createBrainRetrieval({snapshot:async()=>({has_more:false,
    nodes:notes.map(label=>({kind:'memory',status:'active',label}))})},
  {enabled:true,readyForSearch:true,select:async()=>[{index:selected,score:.9}]});
  const args={scope:'10:20',users:['20'],limit:1};
  const options={savedFacts:true};
  assert.equal((await retrieve({...args,query:bicycle},options)).directReply,'Violett.');
  assert.equal((await retrieve({...args,query:bicycle},{...options,recentSpeech:['Alex: '+bicycle]})).directReply,'Violett.');
  assert.equal((await retrieve({...args,query:bicycle},{...options,recentSpeech:['Alex: Mein Fahrrad ist jetzt rot.']})).directReply,'Rot.');
  assert.equal((await retrieve({...args,query:bicycle},{...options,recentSpeech:['Alex: Mein Fahrrad ist jetzt rot.','Alex: Mein Fahrrad ist vielleicht bald grün.']})).directReply,undefined);
  selected=1;
  assert.equal((await retrieve({...args,query:cat},options)).directReply,'Nala.');
  assert.equal((await retrieve({...args,query:cat},{savedClock:true})).directReply,undefined);
  assert.equal((await retrieve({...args,query:bicycle},options)).directReply,undefined);
  assert.equal((await retrieve({...args,query:'Wie heißt meine Katze und welche Farbe hat mein Fahrrad?'},options)).directReply,undefined);
  selected=0;
  notes=[...facts,'Die Farbe meines Fahrrads ist jetzt rot.'];
  assert.equal((await retrieve({...args,query:bicycle},options)).directReply,undefined);
  notes=[...facts,'Das Fahrrad meiner Schwester ist blau.'];
  assert.equal((await retrieve({...args,query:bicycle},options)).directReply,undefined);
  notes=['Meine Katze heißt vielleicht Nala.'];
  assert.equal((await retrieve({...args,query:cat},options)).directReply,undefined);
});

test('direct prices require an exact ranked note and check the whole scoped snapshot for conflicts', async () => {
  const question = 'Was kostet die Reparatur?';
  const date = 'Wann öffnet meine Werkstatt am 12. April?';
  const clock = 'Meine Werkstatt am 12. April öffnet um 8:30 Uhr.';
  const amount = 'Die Reparatur kostet 72,50 Euro.';
  let notes = [clock, amount, 'Die Reparatur kostet 72,5 Euro.'];
  let chosen = [0, 1];
  const retrieve = createBrainRetrieval({snapshot:async () => ({has_more:false,
    nodes:notes.map(label => ({kind:'memory',status:'active',label}))})},
  {enabled:true,readyForSearch:true,select:async () => chosen.map(index => ({index,score:.9}))});
  const args = {scope:'10:20',users:['20'],limit:2};
  const verified = {savedFacts:true,savedClock:true};

  assert.equal((await retrieve({...args,query:question},verified)).directReply,'72 Euro und 50 Cent.');
  assert.equal((await retrieve({...args,query:date+' Und '+question},verified)).directReply,
    'Um 8 Uhr 30.\n72 Euro und 50 Cent.');
  assert.equal((await retrieve({...args,query:question},{savedClock:true})).directReply,undefined);
  assert.equal((await retrieve({...args,query:question},{...verified,recentSpeech:['Alex: '+question]})).directReply,
    '72 Euro und 50 Cent.');
  assert.equal((await retrieve({...args,query:question},{...verified,recentSpeech:['Alex: Das kostet jetzt 80 Euro.']})).directReply,
    undefined);
  assert.equal((await retrieve({...args,query:question,users:['20','30']},verified)).directReply,undefined);

  notes = [clock, amount, 'Die Reparatur ist am Montag.'];
  chosen = [0, 2];
  assert.equal((await retrieve({...args,query:date+' Und '+question},verified)).directReply,undefined);
  notes = [clock, amount, 'Die Reparatur kostet 85 Euro.', 'Die Reparatur ist am Montag.'];
  chosen = [0, 3];
  assert.equal((await retrieve({...args,query:question},verified)).directReply,undefined);
  chosen = [0, 1];
  assert.equal((await retrieve({...args,query:question},verified)).directReply,
    'Dazu habe ich unterschiedliche Preisangaben.');
  chosen = [0, 1, 2];
  assert.equal((await retrieve({...args,query:date+' Und '+question,limit:3},verified)).directReply,
    'Um 8 Uhr 30.\nDazu habe ich unterschiedliche Preisangaben.');

  chosen = [0, 1];
  for (const other of [
    'Die Reparatur soll künftig 85 Euro kosten.',
    'Die Reparatur meiner Schwester kostet 85 Euro.',
    'Die Reparatur kostete 85 Euro.',
    'Die Reparatur ist jetzt kostenlos.',
  ]) {
    notes = [clock, amount, other];
    assert.equal((await retrieve({...args,query:date+' Und '+question},verified)).directReply,undefined,other);
  }
  for (const unverified of ['etwa 72 Euro', '70 bis 80 Euro', '70 Dollar', '70 Euro pro Stunde', '-70 Euro']) {
    notes = [clock, 'Die Reparatur kostet '+unverified+'.'];
    assert.equal((await retrieve({...args,query:question},verified)).directReply,undefined,unverified);
  }
  notes = [clock,'Die Reparatur kostet 70,00 Euro.'];
  assert.equal((await retrieve({...args,query:question},verified)).directReply,'70 Euro.');
  notes = [clock,'Die Reparatur kostet 0,85 Euro.'];
  assert.equal((await retrieve({...args,query:question},verified)).directReply,'85 Cent.');
});

test('a matching approved expression wins over unrelated semantic hits and preserves its speaker',async()=>{
  const {createBrainRetrieval}=await import('../src/brain-retrieval.js');
  const make=(status,label)=>({kind:'memory',status,label,subject:'a',predicate:'slang'});
  const client={snapshot:async()=>({nodes:[make('review','Waffel = Unchecked'),make('active','Gurke = Pause'),make('active','Waffel = Feierabend')]})};
  const lookup=createBrainRetrieval(client,{enabled:true,readyForSearch:true,select:async()=>[{index:1,score:1}]});
  const result=await lookup({scope:'g:a',users:['a'],query:'Was heißt Waffel?',limit:1});
  assert.deepEqual(result.memories,[{value:'Waffel = Feierabend',subject:'a',predicate:'slang'}]);
});

test('approved partners retain their role in semantic search and direct questions without E5',async()=>{
  for(const enabled of [false,true]){
    const client={
      snapshot:async ({scope,users})=>{
        assert.equal(scope,'g:a');assert.deepEqual(users,['a']);
        return {nodes:[
          {kind:'memory',status:'review',subject:'a',predicate:'partner',label:'Private'},
          {kind:'memory',status:'active',subject:'b',predicate:'partner',label:'Other'},
          {kind:'memory',status:'active',subject:'a',predicate:'partner',label:'Robin'},
        ]};
      },
      retrieve:async()=>({memories:[]}),
    };
    const embedding={enabled,readyForSearch:true,select:async()=>[{index:1,score:.9}]};
    const get=createBrainRetrieval(client,embedding);
    const args={scope:'g:a',users:['a'],query:'Mit wem bin ich zusammen?',limit:1};
    assert.deepEqual((await get(args)).memories,[{subject:'a',predicate:'partner',value:'Robin'}]);
    if(enabled)assert.equal((await get({...args,query:'Robin'})).memories[0].predicate,'partner');
  }
});
