"""Loopback-only Kiku Convo inference. No Discord client, file-based memory or remote fallback."""
import argparse
import hmac
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import secrets
import subprocess
import threading

from convo import Model, TOOLS, answer


def completion(model, body):
    messages = body['messages']
    user = messages[-1]
    if user.get('role') != 'user' or not isinstance(user['content'], str):
        raise ValueError()
    context = body.get('kiku', {})
    raw = user['content']
    schema = body.get('response_format', {}).get('json_schema', {})
    name = schema.get('name')
    fields = schema.get('schema', {})
    functions = {t['function']['name'] for t in body.get('tools', []) if t.get('type')=='function'}
    allowed = functions
    if name == 'discord_request':
        allowed = {item['properties']['action']['enum'][0] for item in fields['oneOf']}
    if name == 'conversation_choice':
        allowed = set(fields['properties']['action']['enum'])
        if raw.startswith('Speaker '):
            raw = raw.splitlines()[-1].partition(': ')[-1]
    if len(raw) > 900 or not isinstance(context, dict):
        raise ValueError()
    _, speech, action = answer(model, raw, context.get('facts', []),
                               context.get('previous',''), allowed & TOOLS)
    msg = {'role':'assistant', 'content':speech}
    if name:
        if name == 'voice_evidence':
            result = {'verdict':'reject','evidence':''}
        elif name == 'discord_request':
            result = action or {'action':'none'}
        elif name == 'conversation_choice':
            result = {'action':action['action'] if action else 'none'}
        else:
            raise ValueError()
        msg['content'] = json.dumps(result, ensure_ascii=False)
    elif action and body.get('tool_choice') != 'none':
        kind = action.pop('action')
        msg.update(content=None, tool_calls=[{'id':'call_'+secrets.token_hex(8),'type':'function',
            'function':{'name':kind,'arguments':json.dumps(action, ensure_ascii=False)}}])
    return {'object':'chat.completion', 'model':'kiku-convo',
            'choices':[{'index':0,'message':msg,'finish_reason':'tool_calls' if 'tool_calls' in msg else 'stop'}]}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def setup(self):
        super().setup()
        self.connection.settimeout(4)

    def send_json(self, status, value):
        data = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header('Content-Type','application/json; charset=utf-8')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        if self.path != '/v1/chat/completions':
            return self.send_json(404, {})
        if self.headers.get('Origin') or not hmac.compare_digest(
                self.headers.get('Authorization','').encode(), self.server.auth):
            return self.send_json(403, {})
        try:
            n = int(self.headers['Content-Length'])
            if n < 1 or n > 65536:
                raise ValueError()
            data = json.loads(self.rfile.read(n))
            # Cascade accepts a complete JSON reply even for a streaming request.
            response = completion(self.server.model, data)
        except (ValueError, KeyError, TypeError, IndexError, AttributeError, RecursionError):
            return self.send_json(400, {})
        self.send_json(200, response)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('checkpoint', type=Path)
    parser.add_argument('--port', type=int, default=0)
    parser.add_argument('--studio-host', action='store_true',
                        help='Start the normal Discord launcher with this model for this process only')
    args = parser.parse_args()
    key = secrets.token_hex(32) if args.studio_host else os.environ.pop('HARU_DIALOG_KEY','')
    if len(key)<24:
        parser.error('Supply a random HARU_DIALOG_KEY of at least 24 characters.')
    with HTTPServer(('127.0.0.1',args.port),Handler) as server:
        server.model = Model(args.checkpoint)
        server.auth = ('Bearer '+key).encode()
        url = f'http://127.0.0.1:{server.server_port}/v1/chat/completions'
        print(url, flush=True)
        if not args.studio_host:
            server.serve_forever()
            return
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        root = Path(__file__).resolve().parents[2]
        env = dict(os.environ, HARU_DIALOG_MODEL='kiku-convo', HARU_DIALOG_URL=url, HARU_DIALOG_KEY=key)
        try:
            raise SystemExit(subprocess.call(['node','setup/launch.mjs'],cwd=root,env=env))
        finally:
            server.shutdown()
            thread.join()


if __name__ == '__main__':
    main()
