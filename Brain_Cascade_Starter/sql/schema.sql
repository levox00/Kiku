PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS scopes(id TEXT PRIMARY KEY, epoch INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS people(
 scope TEXT NOT NULL REFERENCES scopes(id), user_id TEXT NOT NULL, display_name TEXT NOT NULL,
 allowed INTEGER NOT NULL CHECK(allowed IN(0,1)), PRIMARY KEY(scope,user_id));
CREATE TABLE IF NOT EXISTS transcripts(
 id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, session TEXT NOT NULL,
 speaker TEXT NOT NULL, external_id TEXT NOT NULL, at_ms INTEGER NOT NULL, text TEXT NOT NULL,
 UNIQUE(scope,session,external_id), UNIQUE(scope,id),
 FOREIGN KEY(scope,speaker) REFERENCES people(scope,user_id));
CREATE INDEX IF NOT EXISTS transcript_batch ON transcripts(scope,session,id);
CREATE TABLE IF NOT EXISTS checkpoints(scope TEXT NOT NULL REFERENCES scopes(id), session TEXT NOT NULL,
 last_id INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(scope,session));
CREATE TABLE IF NOT EXISTS memories(
 id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, subject TEXT NOT NULL,
 kind TEXT NOT NULL CHECK(kind IN('preference','interest','project','goal','experience','fact','relationship','communication')),
 predicate TEXT NOT NULL, value TEXT NOT NULL, object_user TEXT NOT NULL DEFAULT '',
 status TEXT NOT NULL DEFAULT 'active' CHECK(status IN('active','review','historical')),
 origin TEXT NOT NULL CHECK(origin IN('self_report','reported_relationship')),
 created_ms INTEGER NOT NULL, UNIQUE(scope,id), UNIQUE(scope,subject,kind,predicate,value,object_user),
 FOREIGN KEY(scope,subject) REFERENCES people(scope,user_id));
CREATE INDEX IF NOT EXISTS memory_scope_subject ON memories(scope,subject,status);
CREATE TABLE IF NOT EXISTS evidence(
 scope TEXT NOT NULL, memory_id INTEGER NOT NULL, transcript_id INTEGER NOT NULL, quote TEXT NOT NULL,
 PRIMARY KEY(scope,memory_id,transcript_id,quote),
 FOREIGN KEY(scope,memory_id) REFERENCES memories(scope,id) ON DELETE CASCADE,
 FOREIGN KEY(scope,transcript_id) REFERENCES transcripts(scope,id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL REFERENCES scopes(id),
 kind TEXT NOT NULL, entity_id INTEGER, at_ms INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS event_scope_seq ON events(scope,seq);
CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(predicate,value,content='memories',content_rowid='id');
CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
 INSERT INTO memory_fts(rowid,predicate,value) VALUES(new.id,new.predicate,new.value);
END;
CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
 INSERT INTO memory_fts(memory_fts,rowid,predicate,value) VALUES('delete',old.id,old.predicate,old.value);
END;
CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
 INSERT INTO memory_fts(memory_fts,rowid,predicate,value) VALUES('delete',old.id,old.predicate,old.value);
 INSERT INTO memory_fts(rowid,predicate,value) VALUES(new.id,new.predicate,new.value);
END;
-- Defense in depth: no transcript for a non-consenting speaker.
CREATE TRIGGER IF NOT EXISTS transcript_guard BEFORE INSERT ON transcripts BEGIN
 SELECT CASE WHEN NOT EXISTS(SELECT 1 FROM people WHERE scope=new.scope AND user_id=new.speaker AND allowed=1)
 THEN RAISE(ABORT,'speaker consent missing') END;
END;
CREATE TRIGGER IF NOT EXISTS memory_guard BEFORE INSERT ON memories BEGIN
 SELECT CASE WHEN NOT EXISTS(SELECT 1 FROM people WHERE scope=new.scope AND user_id=new.subject AND allowed=1)
 OR (new.object_user<>'' AND NOT EXISTS(SELECT 1 FROM people WHERE scope=new.scope AND user_id=new.object_user AND allowed=1))
 THEN RAISE(ABORT,'subject consent missing') END;
END;
