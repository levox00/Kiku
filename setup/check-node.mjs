const [a,b]=process.versions.node.split('.').map(Number);
if(a<22||(a===22&&b<13))process.exit(1);
if(process.argv[2]==='deps'){
 await Promise.all([import('discord.js'),import('@discordjs/voice'),import('node:sqlite'),import('opusscript')]);
 console.log('Node dependencies OK');
}
