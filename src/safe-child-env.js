// Model and audio workers do not need access to the bot's credentials.
export function safeChildEnv(source=process.env) {
  return Object.fromEntries(Object.entries(source).filter(([key,value]) => typeof value==='string' && !/(?:token|secret|password|passwd|passphrase|api[_-]?key|access[_-]?key|private[_-]?key|credential|authorization)/i.test(key)));
}
