import sys, sqlite3, json, tempfile, unittest, tarfile, io
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'scripts'))
import download_models as dl

class SqlContract(unittest.TestCase):
    def setUp(self):
        self.db=sqlite3.connect(':memory:',isolation_level=None)
        self.db.executescript((ROOT/'sql/schema.sql').read_text())
        for scope in ('a','b'):
            self.db.execute('INSERT INTO scopes(id) VALUES(?)',(scope,))
            self.db.execute('INSERT INTO people VALUES(?,?,?,1)',(scope,'u','Same name'))
            self.db.execute('INSERT INTO people VALUES(?,?,?,0)',(scope,'v','Same name'))
    def add_transcript(self,scope='a',speaker='u',external='x'):
        return self.db.execute('INSERT INTO transcripts(scope,session,speaker,external_id,at_ms,text) VALUES(?,?,?,?,?,?)',(scope,'s',speaker,external,1,'I like Rust')).lastrowid
    def add_memory(self,scope='a',subject='u',obj='',status='review'):
        return self.db.execute("INSERT INTO memories(scope,subject,kind,predicate,value,object_user,status,origin,created_ms) VALUES(?,?,'interest','likes','Rust',?,?,'self_report',1)",(scope,subject,obj,status)).lastrowid
    def search(self,scope):
        return self.db.execute("SELECT m.id FROM memory_fts JOIN memories m ON m.id=memory_fts.rowid WHERE memory_fts MATCH 'Rust' AND m.scope=? AND m.status='active'",(scope,)).fetchall()
    def test_consent(self):
        with self.assertRaises(sqlite3.IntegrityError):self.add_transcript(speaker='v')
        with self.assertRaises(sqlite3.IntegrityError):self.add_memory(subject='v')
        with self.assertRaises(sqlite3.IntegrityError):self.add_memory(obj='v')
    def test_exact_duplicates_and_scope(self):
        self.add_transcript(); self.add_memory(); self.add_memory('b')
        with self.assertRaises(sqlite3.IntegrityError):self.add_transcript()
        with self.assertRaises(sqlite3.IntegrityError):self.add_memory()
    def test_fts_scope_review_delete(self):
        a=self.add_memory(status='review'); b=self.add_memory('b',status='active')
        self.assertEqual(self.search('a'),[]);self.assertEqual(self.search('b'),[(b,)])
        self.db.execute("UPDATE memories SET status='active' WHERE id=?",(a,));self.assertEqual(self.search('a'),[(a,)])
        self.db.execute('DELETE FROM memories WHERE id=?',(a,));self.assertEqual(self.search('a'),[])
        self.db.execute("INSERT INTO memory_fts(memory_fts,rank) VALUES('integrity-check',1)")
    def test_cross_scope_evidence_rejected(self):
        t=self.add_transcript('b');m=self.add_memory('a')
        with self.assertRaises(sqlite3.IntegrityError):self.db.execute('INSERT INTO evidence VALUES(?,?,?,?)',('a',m,t,'Rust'))
    def test_transaction_rollback_and_cascade(self):
        t=self.add_transcript();self.db.execute('BEGIN IMMEDIATE');m=self.add_memory();self.db.execute('INSERT INTO evidence VALUES(?,?,?,?)',('a',m,t,'Rust'));self.db.execute("INSERT INTO checkpoints VALUES('a','s',?)",(t,));self.db.execute("INSERT INTO events(scope,kind,entity_id,at_ms) VALUES('a','memory_proposed',?,1)",(m,));self.db.execute('ROLLBACK')
        for table in ('memories','evidence','checkpoints','events'):self.assertEqual(self.db.execute('SELECT count(*) FROM '+table).fetchone()[0],0)
        m=self.add_memory();self.db.execute('INSERT INTO evidence VALUES(?,?,?,?)',('a',m,t,'Rust'));self.db.execute('DELETE FROM memories WHERE id=?',(m,));self.assertEqual(self.db.execute('SELECT count(*) FROM evidence').fetchone()[0],0)
    def test_incremental_cursor_per_session(self):
        t1=self.add_transcript(external='1');t2=self.add_transcript(external='2');self.db.execute("INSERT INTO checkpoints VALUES('a','s',?)",(t1,));rows=self.db.execute("SELECT id FROM transcripts WHERE scope='a' AND session='s' AND id>(SELECT last_id FROM checkpoints WHERE scope='a' AND session='s')").fetchall();self.assertEqual(rows,[(t2,)])
class Downloads(unittest.TestCase):
    def test_manifest(self):
        c=json.loads((ROOT/'config/default.json').read_text());m=json.loads((ROOT/'config/models.json').read_text())['models'];paths={x['path'] for x in m};self.assertEqual(c['pipeline'],'cascade');self.assertEqual(c['brain']['device'],'cpu');self.assertEqual(len(paths),len(m));self.assertTrue(all(x['url'].startswith('https://') for x in m));self.assertTrue({c['dialog']['model'],c['brain']['model'],c['tts']['en'],c['tts']['de'],c['vad']['model']}<=paths);self.assertIn(c['stt']['model_dir'],[x.get('extract_dir') for x in m]);self.assertEqual(json.loads((ROOT/'prompts/candidate.schema.json').read_text())['required'],['candidates','overflow'])
    def test_magic_and_hash(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/'a';p.write_bytes(b'GGUFsample');s={'path':'a.gguf','min_bytes':8};h=dl.validate(p,s);s['sha256']=h;self.assertEqual(dl.validate(p,s),h);p.write_bytes(b'GGUFdifferent');
            with self.assertRaises(ValueError):dl.validate(p,s)
            p.write_bytes(b'notgguf!!!');
            with self.assertRaises(ValueError):dl.validate(p,{'path':'a.gguf','min_bytes':8})
    def test_safe_extraction(self):
        with tempfile.TemporaryDirectory() as d:
            root=Path(d);arc=root/'a.tar.bz2';dest=root/'models'
            with tarfile.open(arc,'w:bz2') as t:
                for name,data in [('base/encoder.int8.onnx',b'abc'),('../../bad',b'x')]:
                    i=tarfile.TarInfo(name);i.size=len(data);t.addfile(i,io.BytesIO(data))
            dl.unpack(arc,dest,['encoder.int8.onnx']);dl.unpack(arc,dest,['encoder.int8.onnx'],True);self.assertFalse((root/'bad').exists());(dest/'encoder.int8.onnx').write_bytes(b'tamper')
            with self.assertRaises(ValueError):dl.unpack(arc,dest,['encoder.int8.onnx'],True)
    def test_path_escape(self):
        with tempfile.TemporaryDirectory() as d:
            with self.assertRaises(ValueError):dl.within(Path(d),'../escape')
if __name__=='__main__':unittest.main(verbosity=2)
