// Parakeet can turn a tonal sound into a plausible word in any script.
// Work in the recognizer's 24 kHz sample clock. Store only per-frame features,
// independent for every microphone. No language or alphabet is blacklisted.
const samples = 480; // 20 ms
const frameBytes = 2 * samples;
const filler = /^(?:uh+|um+|äh+m*|öh+m*|a+h+|o+h+|hm+|mh+|mm+|huh|cough(?:ing)?|husten|räuspern|humming|summen)$/iu;

function feature(frame) {
  let power=0, diff=0, crossings=0, previous=0;
  let xx=0, xy=0, yy=0;
  for(let i=0;i<frameBytes;i+=2){
    const x=frame.readInt16LE(i);
    power+=x*x;
    if(i){
      if((previous<0)!==(x<0))crossings++;
      diff+=(x-previous)**2;
    }
    previous=x;
    // A sinusoid obeys x[n-6]+x[n+6] = 2*cos(6*w)*x[n].
    // Estimate the residual without assuming a fixed musical pitch.
    if(i>=12 && i<frameBytes-12){
      const y=frame.readInt16LE(i-12)+frame.readInt16LE(i+12);
      xx+=x*x;xy+=x*y;yy+=y*y;
    }
  }
  if(power < samples*(32768*.006)**2)return null;
  const residual=xx ? Math.sqrt(Math.max(0,yy/xx-(xy/xx)**2)) : 0;
  return {crossings, slope:Math.sqrt(diff/power), residual};
}

function nonSpeech(frames) {
  if(frames.length<3)return false;
  // The onset and tail can straddle the 20 ms packet boundary.
  if(frames.length>=4)frames=frames.slice(1,-1);
  let low=0, hiss=0, min=Infinity, max=0, minSlope=Infinity, maxSlope=0;
  for(const {crossings,slope,residual} of frames){
    if(crossings>0 && crossings<=20 && slope<.15 && residual<.24)low++;
    if(crossings>85 && slope>.55 && residual>1)hiss++;
    min=Math.min(min,crossings);max=Math.max(max,crossings);
    minSlope=Math.min(minSlope,slope);maxSlope=Math.max(maxSlope,slope);
  }
  // Strongly tonal hum, unvoiced burst or stationary ringing. Mixed speech
  // (consonants plus vowels) should pass even if the opening is sustained.
  return low>=frames.length*.94 || hiss>=frames.length*.94 ||
    (min>=25 && max-min<=10 && maxSlope-minSlope<.04);
}

export class SpeechEvidence {
  constructor(limit=1500){
    this.frames=new Array(limit);
    this.count=0;
    this.tail=Buffer.alloc(0);
  }
  push(pcm){
    const data=this.tail.length?Buffer.concat([this.tail,pcm]):pcm;
    let offset=0;
    while(offset+frameBytes<=data.length){
      this.frames[this.count++ % this.frames.length]=feature(data.subarray(offset,offset+frameBytes));
      offset+=frameBytes;
    }
    this.tail=offset===data.length?Buffer.alloc(0):Buffer.from(data.subarray(offset));
  }
  voiced(start=0,end=this.count*20){
    if(!Number.isFinite(start)||!Number.isFinite(end)||start<0||end<=start)return [];
    const from=Math.floor(start/20), to=Math.ceil(end/20);
    if(from<this.count-this.frames.length||to>this.count)return [];
    const result=[];
    for(let i=from;i<to;i++){
      const frame=this.frames[i%this.frames.length];
      if(frame)result.push(frame);
    }
    return result;
  }
  noiseOnly(){return nonSpeech(this.voiced(Math.max(0,this.count-this.frames.length)*20));}
  reject(text,start,end){
    const frames=this.voiced(start,end);
    if(nonSpeech(frames))return true;
    // Audio padding and pre-roll are not speech. Only match the entire
    // hesitation, never a sentence beginning with it or a short yes/no.
    const tokens=text.split(/[\s\p{P}]+/u).filter(Boolean);
    return tokens.length>0 && tokens.length<=3 && tokens.every(t=>filler.test(t))
      && (frames.length ? frames.length<=25 : !Number.isFinite(start)||!Number.isFinite(end)||end-start<=600);
  }
}
