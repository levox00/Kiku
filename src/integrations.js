import { ChannelType, MessageFlags, PermissionFlagsBits as P } from 'discord.js';
import { IntegrationSettings, noPing } from './integration-settings.js';
import { IntegrationActions, actionPage } from './integration-actions.js';
import { IntegrationSocial, socialPages, validateSocial } from './integration-social.js';
import { IntegrationSafety, safetyPage, validateSafety } from './integration-safety.js';
import { IntegrationChat, chatPage } from './integration-chat.js';
import { IntegrationSoundboard, soundboardPage } from './integration-soundboard.js';
import { IntegrationVision, visionSection, validateVision } from './integration-vision.js';
import { autonomyPage, validateAutonomy } from './autonomy-page.js';
import { ConversationAutonomy } from './autonomy.js';
import { ConversationTools } from './conversation-tools.js';
import { VoiceRecovery } from './voice-recovery.js';
import { ServerProfiles, voiceAddress } from './server-profile.js';

const supported = [ChannelType.GuildText,ChannelType.GuildVoice];
const view = [P.ViewChannel,P.SendMessages];
const packet = text => ({content:String(text).slice(0,1900),allowedMentions:noPing,flags:MessageFlags.SuppressEmbeds});

export class DiscordIntegrations {
  constructor({client,store,operators,dataDir,session,ask,plan=ask,speak,joinCall,moderation,toolsReady,toolsEnabled=()=>true,hostedDialog,now=Date.now,track=()=>{},serious=()=>false}) {
    Object.assign(this,{client,session,now,track,serious});
    const report = (guild,page,detail) => this.config.report(guild,page,detail);
    const settings = (guild,page='actions') => this.config.get(guild,page);
    this.profiles = new ServerProfiles({client,store,now});
    const deps = {serverName:id=>this.profiles.name(id),client,store,operators,dataDir,session,now,ask,speak,joinCall,report,settings};
    this.seen = new WeakMap();
    this.messages = new Set();
    this.config = new IntegrationSettings({client,store,
      pages:guild=>{
        const pages = socialPages({client,guild});
        pages.find(page=>page.id === 'gaming').sections.push(visionSection({guild}));
        return [chatPage({guild,client}), actionPage({guild}), ...pages,
          soundboardPage({guild,defaults:this.sounds.defaults}),safetyPage({guild}),autonomyPage()];
      },
      validate:(page,value,guild)=>{
        if (page === 'autonomy') return validateAutonomy(value);
        if (page === 'actions') return this.actions.validate(value,guild);
        if (page === 'safety') return validateSafety(value,guild);
        if (page === 'soundboard') return this.sounds.validate(value,guild);
        if (page === 'gaming') validateVision(value,guild);
        if (['relationships','gaming','events'].includes(page)) validateSocial(page,value,guild);
      },
      rows:(guild,page)=>{
        if (page === 'autonomy') return [...this.recovery.rows(guild),...this.tools.rows(guild)];
        if (page === 'actions') return this.actions.rows(guild);
        if (page === 'safety') return this.safety.rows(guild);
        if (page === 'chat' || page === 'soundboard') return [];
        return this.social.rows(guild,page);
      },
      changed:(guild,page)=>{
        this.tools.clear(guild);
        if (['autonomy','relationships','events'].includes(page) && session()?.guildId === guild) this.autonomy.interrupt();
        if (page === 'autonomy') this.recovery.reconfigure(guild);
        if (page === 'chat') this.chat.clear(guild);
        if (page === 'safety') this.safety.expire();
      },
    });
    this.chat = new IntegrationChat({...deps,persona:args=>this.persona(args)});
    const askTool = request=>{
      if(!toolsEnabled())throw Error('Discord tools unavailable.');
      return plan(request);
    };
    this.actions = new IntegrationActions({...deps,ask:askTool,toolsEnabled,hostedDialog});
    this.social = new IntegrationSocial(deps);
    this.autonomy = new ConversationAutonomy({...deps,social:this.social,serious});
    this.recovery = new VoiceRecovery(deps);
    this.sounds = new IntegrationSoundboard(deps);
    this.vision = new IntegrationVision(deps);
    this.safety = new IntegrationSafety(deps);
    this.tools = new ConversationTools({hub:this,store,ask:askTool,moderation,toolsEnabled,ready:toolsReady,hosted:hostedDialog});
    this.say = speak;
  }

  control(request) {
    if (request.method === 'GET') this.track(this.sounds.discover());
    const view = req => {
      const result=this.config.control(req);
      for (const server of result.servers)
        server.pages.push(this.profiles.page(this.client.guilds.cache.get(server.id)));
      return result;
    };
    if (request.method==='POST' && request.body?.page==='profile')
      return this.profiles.save(request.body).then(()=>view({method:'GET'}));
    return view(request);
  }
  persona(args) {
    if (!args.guildId) return '';
    try { return [this.social.persona(args),this.autonomy.style(args),this.tools.voiceCue(args)].filter(Boolean).join(' '); } catch { return ''; }
  }
  notice(guildId) {
    const active = ['safety','chat','events','relationships','gaming','actions','soundboard','autonomy']
      .some(page=>this.config.get(guildId,page).enabled);
    if (!active) return '';
    const safety = this.config.get(guildId,'safety');
    const name=this.profiles.name(guildId) || 'Kiku';
    let message = 'Discord integrations are on. Say “'+name+'” before a request. Confirm actions in voice chat. Recaps and social profiles need opt-in.';
    const cfg = this.config.get(guildId,'autonomy');
    if (cfg.enabled) {
      message += ' Autonomy can choose when to speak.';
      if (cfg.tools!=='off' && cfg.toolVoice) message += ' Events opt-in lets the dialogue model consider recent speech for Discord actions.'+
        (cfg.contextFunny || cfg.contextSerious ? ' Context moderation can also assess the latest speaker.' : '');
      if (cfg.proactive) message += ' Events opt-in allows spontaneous comments about this conversation.';
      if (cfg.mute || cfg.deafen || cfg.move) message += ' Kiku can undo her own timed voice actions.';
    }
    if (safety.enabled) {
      if (safety.spam || safety.loud || safety.overlap) message += safety.preview ?
        ' Voice conflict signals are in preview.' : ' Voice conflict signals are on and may trigger reminders.';
      if (safety.history || safety.logChannel !== 'none') message += ' Live moderation outcomes can be logged with your ID.';
    }
    return message;
  }
  async announce(guild,channel,text) {
    const safety = this.config.get(guild.id,'safety');
    if (!safety.enabled || !safety.announce) return;
    if (!channel?.permissionsFor(guild.members.me)?.has(view)) throw new Error('Kiku needs permission to announce this call in voice chat.');
    await channel.send(packet(text));
  }
  start() {
    this.recovery.start(this.track);
    this.initiative = setInterval(()=>this.track(this.autonomy.tick()),3000);
    this.initiative.unref?.();
    this.toolTimer = setInterval(()=>this.track(this.tools.tick()),1000);
    this.toolTimer.unref?.();
    this.track(this.sounds.discover());
    this.timer = setInterval(()=>this.track(this.tick()),15000);
    this.timer.unref?.();
  }
  async tick() {
    if (this.closed || this.ticking) return;
    this.ticking = true;
    try {
      this.chat.tick();
      if (!this.nextCleanup || this.now() >= this.nextCleanup) {
        this.safety.expire();
        this.nextCleanup = this.now()+3600000;
      }
      await Promise.all([this.actions.tick(),this.social.tick()]);
    } finally { this.ticking = false; }
  }
  close() {
    this.closed = true;
    this.recovery.close();
    this.autonomy.interrupt();
    clearInterval(this.initiative);
    clearInterval(this.toolTimer);
    this.tools.clear();
    clearInterval(this.timer);
    this.actions.close();
    this.sounds.close();
    this.vision.close?.();
    this.chat.buffers.clear();
  }
  kind(text, source) {
    if (!text) return;
    if (this.vision.matches(text)) return 'vision';
    if (this.social.matches(text)) return 'social';
    if (this.actions.matches(text, source)) return 'actions';
    if (this.sounds.matches(text)) return 'sounds';
    if (this.chat.matches(text, source)) return 'chat';
  }
  // Drafts can contain only the first few words of a command.
  candidate(candidate) {
    return voiceAddress(candidate.text,this.profiles.name(this.session()?.guildId)) !== undefined ? {...candidate,text:''} : candidate;
  }
  async dispatch(ctx,kind,addressed,serious=false) {
    if (!ctx.isCurrent()) return;
    if (kind==='social') this.tools.clear(ctx.guild.id);
    if (kind === 'sounds') return this.sounds.handle(ctx,true,serious);
    if (kind && kind !== 'chat') return this[kind].handle(ctx);
    if (!kind && addressed && ctx.source === 'chat' && this.actions.canPropose(ctx) &&
        await this.actions.handle(ctx)) return true;
    if (ctx.source === 'chat' || kind === 'chat') return this.chat.handle(ctx,addressed);
    this.chat.collect(ctx,this.config.get(ctx.guild.id,'chat'));
    return this.sounds.handle(ctx,addressed,serious);
  }
  async message(message) {
    const {guild,author,channel,member} = message;
    if (this.closed || !guild?.available || !author || author.bot || author.system || message.system || message.webhookId ||
        !supported.includes(channel?.type) || member?.id !== author.id || member.guild !== guild || member.pending) return;
    const userId = author.id;
    const mention = /^<@!?(\d+)>[\s,:-]*/u.exec(message.content.trim());
    const addressed = mention?.[1] === this.client.user.id;
    if (!addressed && !this.config.get(guild.id,'chat').ambient) return;
    const text = message.content.trim().slice(addressed ? mention[0].length : 0).trim();
    if ((!text && !addressed) || this.messages.has(message.id)) return;
    const isCurrent = () => !this.closed && guild.available && this.client.guilds.cache.get(guild.id) === guild &&
      guild.channels.cache.get(channel.id) === channel && channel.guild === guild && !!guild.members.me &&
      !!channel.permissionsFor(guild.members.me)?.has(view) && !!channel.permissionsFor(member)?.has(view);
    if (!isCurrent()) return;
    this.messages.add(message.id);
    if (this.messages.size > 1024) this.messages.delete(this.messages.values().next().value);
    const ctx = {guild,channel,member,userId,text,source:'chat',eventId:message.id,message,isCurrent,
      reply:line=>isCurrent() && channel.send(packet(line))};
    if (this.config.get(guild.id,'autonomy').tools!=='off') {
      if (!addressed && [undefined,'actions'].includes(this.kind(text,'chat'))) this.tools.observe(ctx);
      else this.tools.cancel([guild.id,channel.id,userId].join(':'));
    }
    return this.dispatch(ctx,addressed && this.kind(text),addressed);
  }
  // Return synchronously so neither speculative replies nor auto-memory
  // consume private commands. Async work is tied to the same mic and call.
  onFinal({session,userId,text,eventId,isCurrent}) {
    this.autonomy.interrupt();
    this.tools.interrupt();
    const request = voiceAddress(text,this.profiles.name(session.guildId));
    let kind = this.kind(request, 'voice');
    if (!isCurrent() || this.closed) return !!kind;
    const guild = this.client.guilds.cache.get(session.guildId);
    const channel = guild?.channels.cache.get(session.channelId);
    const member = guild?.members.cache.get(userId) ?? guild?.voiceStates.cache.get(userId)?.member;
    const current = () => !this.closed && isCurrent() && session === this.session() && guild?.available &&
      this.client.guilds.cache.get(guild.id) === guild && session.connection?.state?.status === 'ready' &&
      channel?.type === ChannelType.GuildVoice && guild.channels.cache.get(channel.id) === channel &&
      guild.voiceStates.cache.get(userId)?.channelId === channel.id &&
      guild.voiceStates.cache.get(this.client.user.id)?.channelId === channel.id &&
      member?.id === userId && member.user?.bot === false && !member.user.system && !member.pending;
    if (!current()) return !!kind;
    if (!kind && request && this.actions.canPropose({guild,channel,member,source:'voice',text:request})) kind = 'actions';
    let seen = this.seen.get(session);
    if (!seen) this.seen.set(session,seen = new Set());
    const key = userId+':'+eventId;
    if (!eventId || seen.has(key)) return !!kind;
    seen.add(key);
    if (seen.size > 512) seen.delete(seen.values().next().value);
    const reply = line => {
      if (!current()) return false;
      if (kind === 'actions') return channel.send(packet(line));
      return this.say({guildId:guild.id,channelId:channel.id,text:line,isCurrent:current});
    };
    const ctx = {guild,channel,member,userId,source:'voice',eventId,isCurrent:current,reply,text:kind ? request : text};
    try {
      this.social.voice(ctx);
      if (this.config.get(guild.id,'autonomy').tools!=='off') {
        if (!kind && [undefined,'actions'].includes(this.kind(text,'voice'))) this.tools.observe(ctx,session);
        else this.tools.interrupt(true);
      }
      this.track(this.dispatch(ctx,kind,!!request,this.serious(session.guildId,text,channel.id)));
    } catch { this.config.report(guild.id,'chat','Could not process the speech request.'); }
    return !!kind;
  }
}
