// Bounded mapping from PCM bytes sent to one ASR process back to locally
// observed microphone arrival times. Padding has no capture timestamp.
export class CaptureTimeline {
  constructor({bytesPerMs = 48, limit = 12000} = {}) {
    this.bytesPerMs = bytesPerMs;
    this.limit = limit;
    this.spans = [];
  }
  add(startByte, length, captureStart, uncertain = false, elapsedGap = false) {
    if (!(length > 0)) return;
    this.spans.push({start:startByte,end:startByte+length,captureStart,uncertain,elapsedGap});
    if (this.spans.length > this.limit) this.spans.splice(0, this.spans.length - this.limit);
  }
  interval(startMs, endMs) {
    if (!Number.isFinite(startMs) || !Number.isFinite(endMs) || startMs < 0 || endMs < startMs) return null;
    const start = startMs * this.bytesPerMs, end = endMs * this.bytesPerMs;
    if (!this.spans.length || start < this.spans[0].start || end > this.spans.at(-1).end) return null;
    const spans = this.spans.filter(s => s.end > start && s.start < end);
    const actual = spans.filter(s => Number.isFinite(s.captureStart));
    if (!actual.length) return null;
    const first = actual[0], last = actual.at(-1);
    const at = (span, position) => span.captureStart + (Math.max(span.start, Math.min(span.end, position)) - span.start) / this.bytesPerMs;
    const startedAt = at(first, Math.max(start, first.start));
    const endedAt = at(last, Math.min(end, last.end));
    // Elapsed gaps have a measured duration but contain no captured speech.
    // Other interior padding or dropped input makes the estimate uncertain.
    const interiorGap = spans.some(s => s.captureStart === null && (!s.elapsedGap || s.uncertain) &&
      s.start > first.start && s.end < last.end);
    return {startedAt:Math.round(startedAt), endedAt:Math.round(Math.max(startedAt,endedAt)), quality:interiorGap || actual.some(s=>s.uncertain) ? 'arrival_estimate_uncertain' : 'arrival_estimate'};
  }
}
