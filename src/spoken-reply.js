// Filter before sentence splitting, speculative audio, history and HTTP TTS.
// Delimiters can straddle any two SSE deltas. An unfinished hidden block is
// discarded, even if it already contains punctuation or several sentences.
const labels=['analysis:', 'reasoning:', 'thinking:', 'thinking process:', 'internal monologue:',
  'überlegung:', 'überlegungen:', 'gedankengang:', 'analyse:', 'interne notiz:',
  'okay, the user ', 'the user wants me to ', 'user asks me to '];
const tag=/<\s*(\/?)\s*(think(?:ing)?|analysis|reasoning|thought|final|answer)\b[^>]*>|<\|channel\|>\s*(analysis|commentary|final)\s*<\|message\|>|<\|(?:start|end|return)\|>(?:assistant)?/i;
const finalLine=/(?:^|\n)\s*(?:\*\*)?(?:final(?: answer)?|answer|response|(?:finale )?antwort)(?:\*\*)?\s*:\s*(?:\*\*)?/i;

export class SpokenReply {
  pending='';
  hidden=0;
  start=true;
  push(delta, end=false) {
    if(typeof delta==='string')this.pending+=delta;
    let out='';
    while(this.pending){
      const token=tag.exec(this.pending);
      const final=this.hidden && finalLine.exec(this.pending);
      if(final && (!token || final.index<token.index) && this.hidden===-1){
        this.pending=this.pending.slice(final.index+final[0].length);
        this.hidden=0;
        continue;
      }
      const before=token ? this.pending.slice(0,token.index) : this.pending;
      if(this.start && !this.hidden && before.trim()){
        const prefix=before.trimStart().replace(/^\*{1,2}/,'').toLowerCase();
        if(labels.some(label=>prefix.startsWith(label))){this.hidden=-1;this.start=false;continue;}
        else if(!end && !token && labels.some(label=>label.startsWith(prefix)))break;
        this.start=false;
      }
      if(!token){
        if(!end && !this.hidden){
          const channelAt=before.lastIndexOf('<|channel|>');
          const partial=channelAt>=0?channelAt:before.lastIndexOf('<');
          if(partial>=0 && (channelAt>=0 || !before.slice(partial).includes('>') || /^<\|(?:channel|start)\|>[^<]*$/i.test(before.slice(partial)))){
            out+=before.slice(0,partial);
            this.pending=before.slice(partial);
            break;
          }
        }
        if(!this.hidden)out+=end?before.replace(/<[^>]*$/,''):before;
        else if(!end) {this.pending=before.slice(-256);break;}
        this.pending='';
        break;
      }
      const [,close,name,channel]=token;
      if(close && !this.hidden && /^(think|thinking|analysis|reasoning|thought)$/i.test(name)){
        this.orphan=true;
        out='';
      } else if(!this.hidden)out+=before;
      if(token[0].startsWith('<|start|>'))this.hidden=-1;
      if(channel)this.hidden=channel.toLowerCase()==='final'?0:-1;
      else if(name){
        if(/^(final|answer)$/i.test(name)) {if(this.hidden<0)this.hidden=0;}
        else if(close)this.hidden=Math.max(0,this.hidden-1);
        else this.hidden=Math.max(0,this.hidden)+1;
      }
      this.pending=this.pending.slice(token.index+token[0].length);
    }
    return out;
  }
}
export function spokenReply(text,strict=false){
  const filter=new SpokenReply();
  const result=filter.push(text,true).trim();
  return strict && filter.orphan?'':result;
}
