// The only data crossing into the avatar service is a normalized voice level
// and one of these gestures. No text, audio samples, identity or viewer commands.
const gestures = ['nod', 'smile', 'tilt', 'surprise', 'shake', 'blink'];
const tags = gestures.map(name => '[[' + name + ']]');
export const gesturePrompt = 'You control a VTuber avatar. Optionally begin your reply with ONE silent gesture ' +
  tags.join(', ') + ' followed by your spoken reply. Use only a listed gesture and never say or explain it.';

// Keep at most one incomplete tag between streaming deltas. TTS, memory and
// history all see the same plain text, even when the tokens split both brackets.
export class GestureFilter {
  pending = '';
  gesture = null;
  push(delta, end = false) {
    let source = this.pending + delta;
    this.pending = '';
    let text = '';
    while (source) {
      const i = source.indexOf('[');
      if (i < 0) return text + source;
      text += source.slice(0, i);
      source = source.slice(i);
      const lower = source.slice(0, 12).toLowerCase();
      const tag = tags.find(t => lower.startsWith(t));
      if (tag) {
        this.gesture ??= tag.slice(2, -2);
        source = source.slice(tag.length);
      } else if (tags.some(t => t.startsWith(lower))) {
        if (!end) this.pending = source;
        else if (source === '[') text += source;
        break;
      } else {
        text += '[';
        source = source.slice(1);
      }
    }
    return text;
  }
}

export class AvatarDrive {
  constructor(now = Date.now) {
    this.now = now;
    this.until = 0;
    this.reset();
  }
  get active() { return this.now() < this.until; }
  reset() {
    this.level = 0;
    this.lastAudio = -Infinity;
    this.gesture = null;
    this.started = -Infinity;
  }
  // Already-computed RMS of the 20 ms *output* frame at the Discord encoder.
  sample(rms) {
    if (!this.active) return;
    const target = Number.isFinite(rms) ? Math.min(1, Math.max(0, (rms - 0.002) * 9)) : 0;
    this.level += (target - this.level) * (target > this.level ? 0.85 : 0.48);
    this.lastAudio = this.now();
  }
  perform(name) {
    if (!this.active || !gestures.includes(name)) return;
    this.gesture = name;
    this.started = this.now();
  }
  // A short lease avoids changing the dialog prompt if Studio disappears.
  poll(inCall) {
    const now = this.now();
    if (!this.active || !inCall) this.reset();
    this.until = now + 1500;
    const age = Math.max(0, now - this.started);
    return {
      inCall: !!inCall,
      mouth: now - this.lastAudio < 180 ? Math.round(this.level * 100) / 100 : 0,
      gesture: age < 1250 ? this.gesture : null,
      elapsed: age < 1250 ? age : 0,
    };
  }
}
