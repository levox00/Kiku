import { ChannelType } from 'discord.js';
import { FRIENDSHIP_LEVELS } from './brain.js';

const voice = ['move', 'disconnect', 'mute', 'deafen'];
const seriousActions = [...voice, 'warn', 'timeout', 'kick', 'ban'];
const words = text => text.normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu, ' ').trim();

export function defaults() {
  return {
    funny: { enabled: false, action: 'disconnect', channelId: '', phrases: ['Kiku eject me'] },
    serious: {
      enabled: false, action: 'points', channelId: '', phrases: ['you idiot'],
      warning: 'Please keep it respectful. You have {points} warning points.', timeoutMinutes: 5,
      resetMinutes: 1440, resetAfterLast: true,
      steps: [
        { enabled: true, points: 1, action: 'warn', channelId: '', timeoutMinutes: 5 },
        { enabled: true, points: 2, action: 'timeout', channelId: '', timeoutMinutes: 5 },
      ],
    },
    funnyMinBond: 'friend', previewOnly: true, cooldownSeconds: 60,
  };
}

function integer(value, min, max, label) {
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new Error(`${label} must be a whole number from ${min} to ${max}.`);
  }
  return value;
}

function destination(rule, active, guild) {
  if (rule.action !== 'move') return '';
  const id = rule.channelId ?? '';
  if (typeof id !== 'string' || ((active || id) && !/^\d{17,20}$/.test(id)) ||
      (active && guild && guild.channels.cache.get(id)?.type !== ChannelType.GuildVoice)) {
    throw new Error('Choose a voice channel on this server for each enabled move.');
  }
  return id;
}

function ruleSettings(rule, category, fallback, guild) {
  const funny = category === 'funny';
  const limit = funny ? 12 : 50;
  // Saved v0.9 rules used the action itself as the on/off switch. Only the
  // original voice actions may be enabled implicitly by that format.
  const enabled = rule?.enabled === undefined ? voice.includes(rule?.action) : rule.enabled;
  const action = !enabled && rule?.action === 'off' ? fallback.action : rule?.action;
  if (typeof enabled !== 'boolean' || !(funny ? voice : [...seriousActions, 'points']).includes(action)) {
    throw new Error(`Choose a valid ${category} action and switch setting.`);
  }
  if (!Array.isArray(rule.phrases) || rule.phrases.length > limit || (enabled && !rule.phrases.length)) {
    throw new Error(`Enter 1–${limit} phrases for the enabled ${category} rule.`);
  }
  const phrases = rule.phrases.map(value => {
    if (typeof value !== 'string' || value.includes(',') || [...value.trim()].length > 64 ||
        (words(value).match(/[\p{L}\p{N}]/gu)?.length ?? 0) < 2) {
      throw new Error('Use 2–64 characters per phrase, including at least two letters or digits.');
    }
    return value.trim();
  });
  const result = { enabled, action, phrases, channelId: destination(rule, enabled, guild) };
  if (funny) return result;

  const { warning, timeoutMinutes, resetMinutes, resetAfterLast, steps } = { ...fallback, ...rule };
  if (typeof warning !== 'string' || !warning.trim() || [...warning.trim()].length > 300) {
    throw new Error('Enter a warning of 1–300 characters. Kiku adds the speaker mention.');
  }
  if (typeof resetAfterLast !== 'boolean' || !Array.isArray(steps) || steps.length < 1 || steps.length > 8) {
    throw new Error('Choose a reset mode and configure 1–8 point thresholds.');
  }
  const scoring = enabled && action === 'points';
  const thresholds = new Set();
  const checked = steps.map(step => {
    if (typeof step?.enabled !== 'boolean' || !seriousActions.includes(step.action)) {
      throw new Error('Choose an action and switch setting for each threshold.');
    }
    const points = integer(step.points, 1, 1000, 'Points');
    if (thresholds.has(points)) throw new Error('Use a different point total for each threshold.');
    thresholds.add(points);
    return {
      enabled: step.enabled, points, action: step.action,
      channelId: destination(step, scoring && step.enabled, guild),
      timeoutMinutes: integer(step.timeoutMinutes === undefined ? 5 : step.timeoutMinutes, 1, 40320, 'Timeout in minutes'),
    };
  }).sort((a,b) => a.points - b.points);
  if (scoring && !checked.some(step => step.enabled)) throw new Error('Enable at least one point threshold or turn off Serious.');
  return {
    ...result, warning: warning.trim(), steps: checked, resetAfterLast,
    resetMinutes: integer(resetMinutes, 0, 525600, 'Reset in minutes'),
    timeoutMinutes: integer(timeoutMinutes, 1, 40320, 'Timeout in minutes'),
  };
}

export function validate(input, guild) {
  if (typeof input?.previewOnly !== 'boolean' || ![0, 10, 30, 60, 120, 300].includes(input.cooldownSeconds)) {
    throw new Error('Choose a preview mode and a supported cooldown.');
  }
  const { funnyMinBond = 'friend', previewOnly, cooldownSeconds } = input;
  if (typeof funnyMinBond !== 'string' || !Object.hasOwn(FRIENDSHIP_LEVELS, funnyMinBond)) {
    throw new Error('Choose a minimum friendship level for Funny.');
  }
  const base = defaults();
  return {
    funnyMinBond, previewOnly, cooldownSeconds,
    funny: ruleSettings(input.funny, 'funny', base.funny, guild),
    serious: ruleSettings(input.serious, 'serious', base.serious, guild),
  };
}

export function activeActions({ serious, funny }) {
  const actions = [];
  if (serious.enabled) {
    if (serious.action === 'points') {
      for (const step of serious.steps) if (step.enabled) actions.push(step.action);
    } else actions.push(serious.action);
  }
  if (funny.enabled) actions.push(funny.action);
  return [...new Set(actions)];
}

// Preserve the distinction between reporting a phrase and directing it at
// someone. Keep a reported match out of the secondary AI moderation path too.
const reportPrefix = /\b(?:quote|quoted|called me|called him|called her|said|say|saying|translate|the phrase|the expression|zitat|zitiere|sagte|sagt|sag(?: bitte)?(?: nicht)?|gesagt|nannte mich|der ausdruck|übersetze|übersetzt man)$/u;
const reportSuffix = /^(?:gesagt|genannt|zitiert|zu mir gesagt|zu ihm gesagt|zu ihr gesagt)\b/u;
const quotedText = /"[^"\n]+"|„[^“”\n]+[“”]|“[^”\n]+”|«[^»\n]+»|‘[^’\n]+’|(?<!\p{L})'[^'\n]+'(?!\p{L})/gu;

// Each spoken occurrence counts once. At the same position, "du Idiot"
// takes precedence over "du" or "Idiot", even if configured in reverse.
export function match({ serious, funny }, text) {
  if (!serious.enabled && !funny.enabled) return null;
  const said = words(text);
  const outside = text.split(quotedText);
  let reported=false;
  if (serious.enabled) {
    const tokens = said.split(' ');
    const direct = outside.flatMap((part,i)=>i ? [null,...words(part).split(' ')] : words(part).split(' '));
    const phrases = serious.phrases.map(p => words(p).split(' ')).sort((a,b) => b.length - a.length);
    let hits = 0;
    for (let i = 0; i < direct.length;) {
      const found = phrases.find(p => p.every((word,j) => direct[i+j] === word));
      if (found) {
        const before=direct.slice(Math.max(0,i-5),i).join(' ');
        const after=direct.slice(i+found.length,i+found.length+4).join(' ');
        if (reportPrefix.test(before)||reportSuffix.test(after)) reported=true;
        else hits++;
      }
      i += found?.length ?? 1;
    }
    if (hits) return { category: 'serious', hits };
    if (outside.length>1 && tokens.some((_,i)=>phrases.some(p=>p.every((word,j)=>tokens[i+j]===word)))) reported=true;
  }
  if (funny.enabled && funny.phrases.some(p => words(p) === said)) {
    if (outside.length===1 && !reported) return { category: 'funny', hits: 1 };
    reported=true;
  }
  return reported ? {category:'reported',hits:0} : null;
}

export function escalation(rule, before, hits) {
  const points = Math.min(before + hits, 1_000_000);
  const steps = rule.steps.filter(step => step.enabled);
  const highest = steps.at(-1);
  // A single final can skip multiple levels. Fire only the highest reached.
  // In gaps just count. At the last level allow repeats until points expire.
  const step = steps.findLast(s => s.points <= points && (s.points > before || s === highest));
  return { points, step, reset: rule.resetAfterLast && step === highest };
}
